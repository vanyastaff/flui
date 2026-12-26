//! Stack-safe traversal of the retained [`SceneVersion`] a
//! [`Scene`](flui_layer::Scene) holds, walked in place (ADR-0304 §9).
//!
//! Both the windowed renderer and the headless capture path walk a scene in
//! the same order — render a node, descend into its children in paint order,
//! then run the node's own post-children cleanup. Written as recursion, that
//! order costs one Rust stack frame per level, and a stack overflow in Rust is
//! a process abort rather than a recoverable panic: a deep composited chain,
//! which `flui-layer`'s own diagnostic walkers already treat as ordinary
//! (`a_deep_layer_chain_snapshots_without_recursion` walks 30 000 levels), would take
//! the render path down with it.
//!
//! A version is walked as the tree `SceneVersion::flatten` would build from
//! it: each node an offset at its placement, each effect entry its layer over
//! the entries under it, each chunk its recording, each slot the child node
//! where it stands. A partial frame passes its damage, and an entry nothing of
//! which can reach it is stepped over: a chunk, a slot with its child's
//! subtree, and an effect with everything under it. Many siblings are stepped
//! over a block at a time, so the walk tests on the order of the logarithm of
//! their number per one it enters ([`SubtreeCull::missed`]).
//!
//! [`SubtreeCull::missed`]: flui_layer::SubtreeCull::missed
//!
//! The explicit stack owns traversal order; `record_scene` is the shared
//! window/capture recorder. Shader masks and backdrops lower into ordered IR;
//! followers resolve against the scene they stand in and scope their offset
//! until exit. GPU replay chooses each effect's active attachment after
//! recording.

use std::ops::ControlFlow;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{
    Entry, EntryAddress, EntryIndex, Layer, OffsetLayer, PopupView, SceneNodeId, SceneVersion,
    SubtreeCull, TransformLayer,
};
use smallvec::SmallVec;

/// What a visitor wants the walk to do after a node is visited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Continue into this node's children, then run the node's exit step.
    Descend,
    /// Do not visit this node's children, and do not run its exit step. For a
    /// hidden, empty or failed subtree whose enter step acquired no state
    /// requiring cleanup.
    SkipSubtree,
}

/// What the walk visits.
pub(crate) enum Item<'a> {
    /// A layer of a tree, or the layer of a version's effect entry.
    Layer(&'a Layer),
    /// A version's node, at its placement.
    Placed(OffsetLayer),
    /// A version's chunk: its recording, with the content version and
    /// bounds a recording of it is keyed by.
    Chunk(&'a flui_layer::Chunk),
}

/// Where a visited item stands, for what is resolved against the scene
/// around it.
#[derive(Clone, Copy)]
pub(crate) enum Site<'a> {
    /// An entry of a version's node.
    Entry(&'a SceneVersion, EntryAddress),
    /// A version's node itself.
    Node(&'a SceneVersion, SceneNodeId),
}

impl Site<'_> {
    /// The transform that lands a follower standing here on its leader;
    /// `None` when it draws nothing, or nothing here is a follower.
    pub(crate) fn follower_transform(self) -> Option<Matrix4> {
        match self {
            Self::Entry(version, at) => version.follower_transform(at),
            Self::Node(..) => None,
        }
    }

    /// An identity for matching a follower's enter with its exit.
    fn key(self) -> Option<EntryAddress> {
        match self {
            Self::Entry(_, at) => Some(at),
            Self::Node(..) => None,
        }
    }
}

pub(crate) trait SceneVisitor {
    /// Visit an item before its children. Return [`Step::SkipSubtree`] when
    /// this subtree needs no traversal or cleanup, so the walk neither
    /// descends nor runs `exit` for it.
    fn enter(&mut self, site: Site<'_>, item: &Item<'_>) -> Step;

    /// Run an item's post-children cleanup. Never called for an item whose
    /// `enter` returned [`Step::SkipSubtree`].
    fn exit(&mut self, site: Site<'_>, item: &Item<'_>);
}

pub(crate) use crate::painter::walk_scratch::WalkScratch;
use crate::painter::walk_scratch::WalkVisit as Visit;

/// Walk only the chunks of `version` that `cull`, a cull of it, does not skip, in
/// paint order, until `on_chunk` breaks.
pub(crate) fn walk_culled_chunks<'v, F>(
    version: &'v SceneVersion,
    mut cull: SubtreeCull<'v>,
    mut on_chunk: F,
) where
    F: FnMut(EntryAddress, &flui_layer::Chunk, &mut SubtreeCull<'v>) -> ControlFlow<()>,
{
    let mut stack: SmallVec<[(SceneNodeId, usize); 16]> = SmallVec::new();
    stack.push((version.root(), 0));
    while let Some((id, mut position)) = stack.pop() {
        let Some(node) = version.node(id) else {
            continue;
        };
        let entries = node.content().entries();
        while let Some(entry) = entries.get(position) {
            let at = address(id, position);
            let missed = cull.missed(at);
            if missed > 0 {
                position += missed;
                continue;
            }
            position += 1;
            match entry {
                Entry::Effect { .. } => {}
                Entry::Chunk { chunk, .. } => {
                    if on_chunk(at, chunk, &mut cull).is_break() {
                        return;
                    }
                }
                Entry::Slot { node: child, .. } => {
                    stack.push((id, position));
                    stack.push((*child, 0));
                    break;
                }
            }
        }
    }
}

/// Where the entry at `position` of `node` stands.
fn address(node: SceneNodeId, position: usize) -> EntryAddress {
    EntryAddress {
        node,
        entry: EntryIndex::try_from(position)
            .expect("BUG: a boundary's entries are indexed by u32"),
    }
}

/// Walk `version` from its root, visiting what `flatten` would build in the
/// same order, without building it. What cannot reach `cull` is stepped over,
/// an effect with its scope and many siblings a block at a time.
/// Answers how many reaches it tested against the cull.
///
/// Termination: a version's slots form a tree (`SceneOwner::apply` refuses a
/// cycle and a second parent), so every node is entered at most once.
#[cfg(test)]
pub(crate) fn walk_scene<V: SceneVisitor>(
    version: &SceneVersion,
    cull: Option<Rect<f64>>,
    visitor: &mut V,
) -> u64 {
    let mut scratch = WalkScratch::default();
    walk_scene_with_scratch(version, None, cull, &mut scratch, visitor)
}

/// As `walk_scene`, reusing `scratch`'s cull path and traversal stack across
/// frames so a warm walk of any depth allocates nothing (ADR-0463 §6), and visiting only what
/// is under the layer at `under`, where it names one.
pub(crate) fn walk_scene_with_scratch<V: SceneVisitor>(
    version: &SceneVersion,
    under: Option<EntryAddress>,
    cull: Option<Rect<f64>>,
    scratch: &mut WalkScratch,
    visitor: &mut V,
) -> u64 {
    let mut cull =
        cull.map(|rect| version.subtree_cull_with(rect, std::mem::take(&mut scratch.cull)));
    let stack = &mut scratch.stack;
    stack.clear();
    let content_of = |node| version.node(node).map(flui_layer::SceneNode::content);
    stack.push(match under {
        None => Visit::Node(version.root()),
        Some(at) => Visit::Entries {
            node: at.node,
            next: at.entry.get() + 1,
            end: content_of(at.node).map_or(0, |content| content.scope_end(at.entry.get())),
            open: SmallVec::new(),
        },
    });
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Node(id) => {
                let Some(node) = version.node(id) else {
                    continue;
                };
                let placed = Item::Placed(OffsetLayer::new(node.placement().offset()));
                if visitor.enter(Site::Node(version, id), &placed) == Step::SkipSubtree {
                    continue;
                }
                stack.push(Visit::Leave(id));
                stack.push(Visit::Entries {
                    node: id,
                    next: 0,
                    end: node.content().entries().len(),
                    open: SmallVec::new(),
                });
            }
            Visit::Leave(id) => {
                if let Some(node) = version.node(id) {
                    let placed = Item::Placed(OffsetLayer::new(node.placement().offset()));
                    visitor.exit(Site::Node(version, id), &placed);
                }
            }
            Visit::Entries {
                node: id,
                next,
                end,
                mut open,
            } => {
                let Some(node) = version.node(id) else {
                    continue;
                };
                let content = node.content();
                let entries = &content.entries()[..end];
                let mut position = next;
                let mut descended = false;
                while let Some(entry) = entries.get(position) {
                    let at = address(id, position);
                    // The entries are in paint order and an effect's scope is
                    // contiguous: an entry whose parent is not the innermost
                    // open effect closes the effects above its parent.
                    close_until(version, id, &mut open, entry.parent(), visitor);
                    // What cannot land in the damage is stepped over whole, an
                    // effect with its scope, up to a sibling that can or the
                    // end of the parent: no effect opens or closes among it.
                    if let Some(cull) = cull.as_mut() {
                        let missed = cull.missed(at);
                        if missed > 0 {
                            position += missed;
                            continue;
                        }
                    }
                    match entry {
                        Entry::Effect { .. } => {
                            let layer = content
                                .effect_layer(at.entry)
                                .expect("BUG: a boundary's effect entry holds its layer");
                            match visitor.enter(Site::Entry(version, at), &Item::Layer(layer)) {
                                Step::Descend => {
                                    open.push(at.entry);
                                    position += 1;
                                }
                                Step::SkipSubtree => position = content.scope_end(position),
                            }
                        }
                        Entry::Chunk { chunk, .. } => {
                            position += 1;
                            let item = Item::Chunk(chunk);
                            if visitor.enter(Site::Entry(version, at), &item) == Step::Descend {
                                visitor.exit(Site::Entry(version, at), &item);
                            }
                        }
                        Entry::Slot { node: child, .. } => {
                            stack.push(Visit::Entries {
                                node: id,
                                next: position + 1,
                                end,
                                open: std::mem::take(&mut open),
                            });
                            stack.push(Visit::Node(*child));
                            descended = true;
                            break;
                        }
                    }
                }
                if !descended {
                    close_until(version, id, &mut open, None, visitor);
                }
            }
        }
    }
    match cull {
        Some(cull) => {
            let tested = cull.reaches_tested();
            scratch.cull = cull.into_scratch();
            tested
        }
        None => 0,
    }
}

/// Exits the open effects of `node` above `parent`, innermost first.
fn close_until<V: SceneVisitor>(
    version: &SceneVersion,
    node: SceneNodeId,
    open: &mut SmallVec<[EntryIndex; 8]>,
    parent: Option<EntryIndex>,
    visitor: &mut V,
) {
    while let Some(&entry) = open.last()
        && Some(entry) != parent
    {
        open.pop();
        let layer = version
            .node(node)
            .and_then(|held| held.content().effect_layer(entry))
            .expect("BUG: an entered effect's node and layer outlive its scope");
        let at = EntryAddress { node, entry };
        visitor.exit(Site::Entry(version, at), &Item::Layer(layer));
    }
}

/// Record every consumer through the same layer semantics; GPU effects remain
/// ordered IR. A partial frame passes its damage as `cull`, and a full frame
/// is culled by the surface: a node nothing of which lands on it is not
/// entered. `reads` says whether a chunk may replay its kept recording.
/// Answers what the walk and the recording did.
///
/// A display list or an effect layer whose recording meets a fault of its own
/// is left out inside its [`ChunkScope`] and counted in the answer
/// (ADR-0463), and so is one the slot holds for a panic (ADR-0540 §2); every
/// other error is the frame's.
///
/// [`ChunkScope`]: crate::painter::ChunkScope
#[cfg(any(test, feature = "testing"))]
pub(crate) fn record_scene(
    scene: &SceneVersion,
    cull: Option<Rect<f64>>,
    reads: crate::record::cache::CachePolicy,
    backend: &mut crate::layers::dispatcher::LayerDispatcher<'_>,
) -> crate::Result<flui_foundation::RasterCounters> {
    let mut left_out = LeftOutTally::default();
    let mut counters = record_pass(scene, None, cull, reads, backend, &mut left_out)?;
    left_out.write_into(&mut counters);
    Ok(counters)
}

/// As [`record_scene`], in full, of what the surface of `scene` shows: its window, or the page of
/// one of its popups.
pub(crate) fn record_surface(
    scene: &flui_layer::Scene,
    reads: crate::record::cache::CachePolicy,
    backend: &mut crate::layers::dispatcher::LayerDispatcher<'_>,
) -> crate::Result<flui_foundation::RasterCounters> {
    let mut left_out = LeftOutTally::default();
    let (version, popup) = (scene.version(), scene.popup());
    let mut counters = record_pass(version, popup, None, reads, backend, &mut left_out)?;
    left_out.write_into(&mut counters);
    Ok(counters)
}

/// The display lists and effect layers one frame left out, over every
/// region pass of it: each counted once however many passes reach it, and
/// the first's region the union of what each pass left out of it.
#[derive(Default)]
pub(crate) struct LeftOutTally {
    sites: rustc_hash::FxHashSet<EntryAddress>,
    count: u64,
    first: Option<(Option<EntryAddress>, flui_foundation::LeftOut)>,
}

impl LeftOutTally {
    /// Notes the list or layer at `site` left out for `kind`; `bounds`
    /// answers where, in the frame's device pixels, this pass left it out.
    fn note(
        &mut self,
        site: Option<EntryAddress>,
        kind: flui_foundation::LayerFault,
        bounds: impl FnOnce() -> Rect<i32>,
    ) {
        // A site no pass left out before counts; a node's own site has no
        // address and counts each time.
        if site.is_none_or(|at| self.sites.insert(at)) {
            self.count = self.count.saturating_add(1);
        }
        match &mut self.first {
            None => self.first = Some((site, flui_foundation::LeftOut::new(kind, bounds()))),
            Some((first, left_out)) if site.is_some() && *first == site => {
                left_out.bounds = union_of_pixels(left_out.bounds, bounds());
            }
            Some(_) => {}
        }
    }

    /// Sets the frame's count and first region on `counters`.
    pub(crate) fn write_into(self, counters: &mut flui_foundation::RasterCounters) {
        counters.chunks_left_out = self.count;
        counters.first_left_out = self.first.map(|(_, left_out)| left_out);
    }
}

/// The smallest rect of whole pixels holding both; one that holds no pixel
/// adds none.
fn union_of_pixels(a: Rect<i32>, b: Rect<i32>) -> Rect<i32> {
    let holds_none = |rect: &Rect<i32>| rect.right() <= rect.left() || rect.bottom() <= rect.top();
    if holds_none(&b) {
        return a;
    }
    if holds_none(&a) {
        return b;
    }
    Rect::from_min_max(
        flui_foundation::geometry::Point::new(a.left().min(b.left()), a.top().min(b.top())),
        flui_foundation::geometry::Point::new(a.right().max(b.right()), a.bottom().max(b.bottom())),
    )
}

/// One pass of [`record_scene`], culled by `cull`: what it left out goes to
/// `left_out`, which the frame's passes share, and not to its answer. For a surface of a popup it
/// records the popup's page alone, uncut: `cull` is measured in the window.
pub(crate) fn record_pass(
    scene: &SceneVersion,
    popup: Option<&PopupView>,
    cull: Option<Rect<f64>>,
    reads: crate::record::cache::CachePolicy,
    backend: &mut crate::layers::dispatcher::LayerDispatcher<'_>,
    left_out: &mut LeftOutTally,
) -> crate::Result<flui_foundation::RasterCounters> {
    use crate::record::fault::{ErrorScope, error_scope};

    struct Recorder<'a, 'b> {
        backend: &'a mut crate::layers::dispatcher::LayerDispatcher<'b>,
        error: Option<crate::Error>,
        counters: flui_foundation::RasterCounters,
        reads: crate::record::cache::CachePolicy,
        left_out: &'a mut LeftOutTally,
    }
    impl Recorder<'_, '_> {
        /// Notes the list or layer at `site` left out for `fault`, `local`
        /// its bounds where the painter stands now. When an unregistered
        /// external texture caused the fault, records its bounds on the
        /// registry so registering that id owes them to the slot's damage
        /// tracker (ADR-0463 §3).
        fn leave_out(
            &mut self,
            site: Site<'_>,
            fault: crate::record::budget::ScopeFault,
            local: Option<Rect<f64>>,
        ) {
            let bounds = self.backend.painter().left_out_bounds(local);
            if let Some(texture_id) = fault.missing_texture {
                self.backend
                    .painter_mut()
                    .note_missing_texture(texture_id, bounds);
            }
            self.left_out.note(site.key(), fault.kind, || bounds);
        }

        /// Takes an error an effect's entry returned: refused inside the
        /// entry's scope when it is the layer's own, the frame's otherwise.
        fn refuse(&mut self, scope: &mut crate::painter::ChunkScope, error: crate::Error) {
            match error_scope(&error) {
                ErrorScope::Layer(kind) => scope.refuse(kind),
                ErrorScope::Frame => {
                    self.error.get_or_insert(error);
                }
            }
        }

        /// Begins the recording of the entry at `site`, so that an unwind says which entry it
        /// was, or leaves it out where the slot holds it for a panic (ADR-0540 §2).
        fn begin_entry(&mut self, site: Site<'_>, item: &Item<'_>) -> bool {
            let Site::Entry(version, at) = site else {
                return true;
            };
            if self.backend.painter_mut().begin_entry(version, at) {
                return true;
            }
            let (local, textures) = match item {
                Item::Chunk(chunk) => (chunk.commands().bounds(), chunk.textures()),
                Item::Layer(_) | Item::Placed(_) => (None, &[][..]),
            };
            let bounds = self.backend.painter().left_out_bounds(local);
            // A texture registered after the panic owes the list its region, as one that was
            // refused for the texture is owed it (ADR-0463 §3).
            for texture in textures {
                (self.backend.painter_mut()).note_missing_texture(*texture, bounds);
            }
            let kind = flui_foundation::LayerFault::Panicked;
            self.left_out.note(site.key(), kind, || bounds);
            false
        }

        fn enter_layer(&mut self, site: Site<'_>, layer: &Layer) -> Step {
            match layer {
                // On the popup's surface, not on this one (ADR-0536 §5).
                Layer::Popup(_) => return Step::SkipSubtree,
                Layer::MeshSurface(layer) => {
                    return if self.backend.painter_mut().begin_mesh_surface(layer) {
                        Step::Descend
                    } else {
                        Step::SkipSubtree
                    };
                }
                Layer::Picture(picture) => {
                    let scope = self.backend.painter_mut().begin_list();
                    crate::layers::routing::dispatch_commands(picture.picture(), self.backend);
                    match scope.finish(self.backend.painter_mut(), None) {
                        None => self
                            .backend
                            .painter_mut()
                            .note_recorded_chunk(picture.picture().bounds()),
                        Some(kind) => self.leave_out(site, kind, picture.picture().bounds()),
                    }
                    return Step::Descend;
                }
                _ => {}
            }
            // An effect whose own input is refused opens nothing: its entry
            // records inside a scope that takes back whatever it began.
            let mut scope = self.backend.painter_mut().begin_effect_entry();
            let mut local = None;
            let mut kernels = None;
            let step = match layer {
                Layer::Follower(_) => match (site.follower_transform(), site.key()) {
                    (Some(transform), Some(at)) => {
                        self.backend
                            .push_follower(at, &TransformLayer::at_rest(transform));
                        Step::Descend
                    }
                    _ => Step::SkipSubtree,
                },
                Layer::ImageFilter(layer) => {
                    kernels = self.backend.enter_image_filter(layer);
                    Step::Descend
                }
                Layer::BackdropFilter(layer) => {
                    local = Some(layer.bounds());
                    let filter = layer.filter_at(self.backend.painter_mut().track_time());
                    match self.backend.painter_mut().record_backdrop_filter(
                        layer.bounds(),
                        &filter,
                        layer.blend_mode(),
                        layer.group(),
                    ) {
                        Ok(drawn) => {
                            kernels = drawn;
                            Step::Descend
                        }
                        Err(error) => {
                            self.refuse(&mut scope, error);
                            Step::SkipSubtree
                        }
                    }
                }
                Layer::ShaderMask(layer) => {
                    local = Some(layer.bounds());
                    match self
                        .backend
                        .painter_mut()
                        .begin_shader_mask(layer.bounds(), layer.shader())
                    {
                        Ok(true) => Step::Descend,
                        Ok(false) => Step::SkipSubtree,
                        Err(error) => {
                            self.refuse(&mut scope, error);
                            Step::SkipSubtree
                        }
                    }
                }
                _ => {
                    self.backend.enter_layer(layer);
                    Step::Descend
                }
            };
            if let Some(kind) = scope.finish(self.backend.painter_mut(), None) {
                self.leave_out(site, kind, local);
                return Step::SkipSubtree;
            }
            if let (Some(at), Some(kernels)) = (site.key(), kernels) {
                self.backend.painter_mut().note_kernels(at, kernels);
            }
            step
        }

        fn exit_layer(&mut self, site: Site<'_>, layer: &Layer) {
            match layer {
                Layer::Follower(_) => {
                    if let Some(at) = site.key() {
                        self.backend.pop_follower(at);
                    }
                }
                Layer::ShaderMask(layer) => {
                    if let Err(error) = self.backend.painter_mut().end_shader_mask(
                        layer.bounds(),
                        layer.shader(),
                        layer.blend_mode(),
                    ) && self.error.is_none()
                    {
                        self.error = Some(error);
                    }
                }
                Layer::BackdropFilter(_) => {}
                Layer::MeshSurface(_) => self.backend.painter_mut().end_mesh_surface(),
                _ => self.backend.exit_layer(layer),
            }
        }
    }
    impl SceneVisitor for Recorder<'_, '_> {
        fn enter(&mut self, site: Site<'_>, item: &Item<'_>) -> Step {
            if self.error.is_some() {
                return Step::SkipSubtree;
            }
            if let Err(error) = self.backend.painter().recording_result() {
                self.error = Some(error);
                return Step::SkipSubtree;
            }
            self.backend.flush_active_transform();
            if let Site::Node(version, id) = site {
                self.counters.nodes_entered = self.counters.nodes_entered.saturating_add(1);
                if let Some(node) = version.node(id) {
                    self.backend
                        .painter_mut()
                        .sync_scene_node(id, node.content());
                }
            }
            if !self.begin_entry(site, item) {
                return Step::SkipSubtree;
            }
            let step = match item {
                Item::Layer(layer) => self.enter_layer(site, layer),
                Item::Placed(offset) => {
                    self.backend.enter_offset(offset);
                    Step::Descend
                }
                Item::Chunk(chunk) => {
                    use crate::painter::ChunkStart;
                    match self.backend.painter_mut().begin_chunk(chunk, self.reads) {
                        ChunkStart::Replayed => {
                            self.counters.recording_cache_hits =
                                self.counters.recording_cache_hits.saturating_add(1);
                        }
                        ChunkStart::Record(scope) => {
                            crate::layers::routing::dispatch_commands(
                                chunk.commands(),
                                self.backend,
                            );
                            let origin = match site {
                                Site::Entry(version, at) => version.node(at.node).map(|node| {
                                    crate::record::cache::ChunkOrigin {
                                        slot: crate::record::cache::ChunkSlot {
                                            node: at.node,
                                            owner: chunk.owner(),
                                            ordinal: chunk.ordinal(),
                                        },
                                        content: node.content(),
                                    }
                                }),
                                Site::Node(..) => None,
                            };
                            match scope.finish(self.backend.painter_mut(), origin) {
                                None => {
                                    self.counters.chunks_recorded =
                                        self.counters.chunks_recorded.saturating_add(1);
                                    self.backend
                                        .painter_mut()
                                        .note_recorded_chunk(chunk.commands().bounds());
                                }
                                Some(kind) => {
                                    self.leave_out(site, kind, chunk.commands().bounds());
                                }
                            }
                        }
                    }
                    Step::Descend
                }
            };
            if let Site::Entry(version, _) = site {
                self.backend.painter_mut().end_entry(version);
            }
            if step == Step::Descend
                && let Err(error) = self.backend.painter().recording_result()
            {
                self.error = Some(error);
            }
            step
        }

        fn exit(&mut self, site: Site<'_>, item: &Item<'_>) {
            self.backend.flush_active_transform();
            match item {
                Item::Layer(layer) => self.exit_layer(site, layer),
                Item::Placed(offset) => self.backend.exit_offset(offset),
                Item::Chunk(_) => {}
            }
            if self.error.is_none()
                && let Err(error) = self.backend.painter().recording_result()
            {
                self.error = Some(error);
            }
        }
    }
    /// Ends the walk's mesh surfaces on every exit: one a panic left open gives the frame's
    /// recording back, and a surface no scene took goes (ADR-0438).
    struct MeshSurfaceScope<'a, 'b>(&'a mut crate::layers::dispatcher::LayerDispatcher<'b>);
    impl Drop for MeshSurfaceScope<'_, '_> {
        fn drop(&mut self) {
            self.0.painter_mut().end_mesh_surfaces();
        }
    }
    backend.painter_mut().evict_retired_scene_nodes(scene);
    backend.painter_mut().forget_gone_filters(scene);
    backend.painter_mut().end_mesh_surfaces();
    // Where the page lies on the surface, and the layer it is under; `None` for a popup the scene
    // holds no page of, whose surface is empty.
    let page = match popup {
        None => None,
        Some(view) => {
            let Some((under, layer)) = scene.popup(view.popup()) else {
                return Ok(flui_foundation::RasterCounters::default());
            };
            // The walk starts inside this node, so its visit does not say what the node holds now.
            if let Some(node) = scene.node(under.node) {
                backend
                    .painter_mut()
                    .sync_scene_node(under.node, node.content());
            }
            let placed = TransformLayer::at_rest(view.to_surface(layer.page().min));
            Some((under, Layer::from(placed)))
        }
    };
    let cull = match page {
        None => Some(cull.unwrap_or_else(|| backend.painter().viewport_bounds())),
        Some(_) => None,
    };
    let surfaces = MeshSurfaceScope(backend);
    let mut scratch = surfaces.0.painter_mut().take_walk_scratch();
    let mut recorder = Recorder {
        backend: &mut *surfaces.0,
        error: None,
        counters: flui_foundation::RasterCounters::default(),
        reads,
        left_out,
    };
    if let Some((_, placed)) = &page {
        recorder.backend.enter_layer(placed);
    }
    let under = page.as_ref().map(|(under, _)| *under);
    let cull_tests = walk_scene_with_scratch(scene, under, cull, &mut scratch, &mut recorder);
    if let Some((_, placed)) = &page {
        recorder.backend.flush_active_transform();
        recorder.backend.exit_layer(placed);
    }
    let error = recorder.error;
    let mut counters = recorder.counters;
    surfaces.0.painter_mut().restore_walk_scratch(scratch);
    if let Some(error) = error {
        return Err(error);
    }
    counters.cull_tests = cull_tests;
    Ok(counters)
}

/// Warns once for a frame that left anything out, with the count and the
/// first region (ADR-0463 §4); a frame that left nothing out says nothing.
pub(crate) fn report_left_out(counters: &flui_foundation::RasterCounters) {
    if counters.chunks_left_out != 0 {
        tracing::warn!(
            event = "frame_left_out",
            left_out = counters.chunks_left_out,
            first = ?counters.first_left_out,
            "the frame left out display lists or effect layers that faulted; the rest drew"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_layer::{Effect, LayerTree};

    /// The order both production walkers must produce, recorded as a string so
    /// a mismatch reads as the sequence rather than an index.
    #[derive(Default)]
    struct Recorder {
        log: Vec<String>,
    }

    impl SceneVisitor for Recorder {
        fn enter(&mut self, site: Site<'_>, item: &Item<'_>) -> Step {
            let kind = match item {
                Item::Layer(flui_layer::Layer::Offset(_)) => "offset",
                Item::Layer(flui_layer::Layer::ClipRect(_)) => "clip",
                Item::Layer(_) => "other",
                Item::Placed(_) => "node",
                Item::Chunk(_) => "chunk",
            };
            self.log.push(format!("{kind}{}", label(site)));
            Step::Descend
        }

        fn exit(&mut self, site: Site<'_>, _item: &Item<'_>) {
            self.log.push(format!("cleanup{}", label(site)));
        }
    }

    fn label(site: Site<'_>) -> String {
        match site {
            Site::Entry(_, at) => format!("@{}", at.entry.get()),
            Site::Node(..) => String::new(),
        }
    }

    fn offset() -> flui_layer::Layer {
        flui_layer::Layer::Offset(flui_layer::OffsetLayer::new(
            flui_foundation::geometry::Offset::ZERO,
        ))
    }

    /// The property the module exists for: a deep chain walks on a small
    /// stack, because the walk allocates its work on the heap.
    ///
    /// `flui-layer`'s diagnostic walkers are held to the same standard, at a
    /// greater depth, by `a_deep_layer_chain_snapshots_without_recursion`
    /// (`flui-layer/tests/inspect.rs`).
    #[test]
    fn a_deep_chain_survives_a_small_stack() {
        const DEPTH: usize = 10_000;

        let mut tree = LayerTree::new(offset());
        let mut parent = tree.root();
        for _ in 1..DEPTH {
            parent = tree.push_child(parent, offset());
        }

        let version = SceneVersion::from_tree(&tree);
        let visited = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut rec = Recorder::default();
                walk_scene(&version, None, &mut rec);
                rec.log.len()
            })
            .expect("spawn the small-stack walker thread")
            .join()
            .expect("the walk must not overflow a small stack on a deep chain");

        assert_eq!(
            visited,
            (DEPTH + 1) * 2,
            "the node and every effect entered and exited, on a 64 KiB stack"
        );
    }

    /// What a walk visits, as text two walks can be compared by: a node's
    /// placement and an offset layer read alike, a chunk and the picture
    /// that holds a copy of its recording read alike, and a follower names the
    /// transform it resolves.
    #[derive(Default)]
    struct Trace {
        log: Vec<String>,
        entered: usize,
    }

    impl SceneVisitor for Trace {
        fn enter(&mut self, site: Site<'_>, item: &Item<'_>) -> Step {
            self.entered += 1;
            let line = match item {
                Item::Placed(offset) | Item::Layer(flui_layer::Layer::Offset(offset)) => {
                    format!("offset {:?}", offset.offset())
                }
                Item::Chunk(chunk) => format!("chunk {:x}", chunk.commands().fingerprint()),
                Item::Layer(flui_layer::Layer::Picture(picture)) => {
                    format!("chunk {:x}", picture.picture().fingerprint())
                }
                Item::Layer(layer @ flui_layer::Layer::Follower(_)) => {
                    // The version and the tree resolve a chain in their own
                    // order of products: equal to well under a pixel.
                    let transform = site
                        .follower_transform()
                        .map(|matrix| matrix.m.map(|value| format!("{value:.6}")).join(" "));
                    format!("{layer:?} at {transform:?}")
                }
                Item::Layer(layer) => format!("{layer:?}"),
            };
            self.log.push(line);
            Step::Descend
        }

        fn exit(&mut self, _site: Site<'_>, _item: &Item<'_>) {
            self.log.push("exit".to_owned());
        }
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).expect("below a usize")
        }

        fn signed(&mut self, scale: f64) -> f64 {
            let unit = f64::from(u32::try_from(self.next() % 1_000).expect("below 1 000"));
            (unit / 500.0 - 1.0) * scale
        }
    }

    const SURFACE: flui_layer::SurfaceKey = flui_layer::SurfaceKey {
        size: (400, 400),
        generation: flui_foundation::SurfaceGeneration::ZERO,
    };

    /// A chunk of `owner` that fills a 10×10 square at `at`, in an opaque
    /// color no other square of the test binary has: a test that tells chunks
    /// apart by their recording's fingerprint, which a version and the tree
    /// it flattens to share, tells apart two squares at one `at`.
    fn square(
        owner: usize,
        version: flui_layer::ContentVersion,
        at: (f64, f64),
    ) -> std::sync::Arc<flui_layer::Chunk> {
        static PAINTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let painted = PAINTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(painted < 1 << 24, "BUG: more squares than opaque colors");
        let mut canvas = flui_painting::Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(at.0, at.1, 10.0, 10.0),
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::from_argb(
                0xFF00_0000 | painted,
            )),
        );
        std::sync::Arc::new(flui_layer::Chunk::new(
            flui_foundation::RenderId::new(owner),
            0,
            version,
            canvas.finish(),
        ))
    }

    fn random_effect(rng: &mut Rng, link: flui_layer::LayerLink, led: &mut bool) -> Effect {
        use flui_foundation::geometry::{Offset, Size};
        use flui_layer::{ClipRectLayer, FollowerLayer, LeaderLayer, TransformLayer};
        match rng.below(5) {
            0 => Effect::from(OffsetLayer::new(Offset::new(
                rng.signed(40.0),
                rng.signed(40.0),
            ))),
            1 => Effect::from(TransformLayer::at_rest(
                Matrix4::translation(rng.signed(30.0), rng.signed(30.0), 0.0)
                    * Matrix4::rotation_z(rng.signed(1.0)),
            )),
            2 => Effect::from(ClipRectLayer::new(
                Rect::from_xywh(rng.signed(50.0), rng.signed(50.0), 60.0, 60.0),
                flui_painting::paint::Clip::HardEdge,
            )),
            3 if !std::mem::replace(led, true) => Effect::from(LeaderLayer::with_offset(
                link,
                Size::new(20.0, 20.0),
                Offset::new(rng.signed(30.0), rng.signed(30.0)),
            )),
            3 => Effect::from(OffsetLayer::zero()),
            _ => Effect::from(
                FollowerLayer::new(link)
                    .with_target_offset(Offset::new(rng.signed(20.0), rng.signed(20.0)))
                    .with_size(Size::new(10.0, 10.0)),
            ),
        }
    }

    /// A random version of `count` boundaries, nested effects, chunks,
    /// leaders and followers.
    fn random_version(rng: &mut Rng, count: usize) -> SceneVersion {
        use flui_layer::{BoundaryContent, Placement, SceneOp, SceneOwner};
        let link = flui_layer::LayerLink::new();
        let mut led = false;
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let mut nodes: Vec<SceneNodeId> = vec![writer.current().root()];
        let mut parents = vec![0];
        for index in 1..count {
            nodes.push(writer.mint_node());
            parents.push(rng.below(index));
        }
        let mut publishes = Vec::new();
        for (index, &node) in nodes.iter().enumerate() {
            let mut content = BoundaryContent::builder();
            let mut ordinal = 0;
            let children: Vec<usize> = (1..count).filter(|&c| parents[c] == index).collect();
            let mut pending = children.iter().copied();
            for _ in 0..rng.below(10) {
                match rng.below(4) {
                    0 => {
                        let layer = random_effect(rng, link, &mut led);
                        content.push_effect(
                            layer,
                            flui_foundation::RenderId::new(index + 1),
                            ordinal,
                        );
                        ordinal += 1;
                    }
                    1 => {
                        content.pop_effect();
                    }
                    _ => {
                        if let Some(child) = pending.next() {
                            content.slot(nodes[child]);
                        } else {
                            let version = writer.next_content_version().expect("a version");
                            let at = (rng.signed(100.0) + 150.0, rng.signed(100.0) + 150.0);
                            content.chunk(square(index + 1, version, at));
                        }
                    }
                }
            }
            for child in pending {
                content.slot(nodes[child]);
            }
            publishes.push(SceneOp::Publish {
                node,
                content: std::sync::Arc::new(content.finish()),
            });
        }
        for op in publishes.into_iter().rev() {
            writer.push(op);
        }
        for &node in nodes.iter().skip(1).rev() {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(flui_foundation::geometry::Offset::new(
                    rng.signed(60.0),
                    rng.signed(60.0),
                ))
                .expect("a finite offset"),
            });
        }
        owner.apply(SURFACE).expect("a random tree applies");
        owner.current().clone()
    }

    /// A version is walked as the tree it flattens to, made a scene of its
    /// own (`SceneVersion::from_tree`, one node): the same layers,
    /// chunks and placements in the same order, each follower at the same
    /// transform, over random trees of boundaries and effects.
    #[test]
    fn a_version_walks_as_its_flattened_tree() {
        for case in 0..2_000_u64 {
            let mut rng =
                Rng(0x2545_F491_4F6C_DD1D ^ (case + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let count = 1 + rng.below(6);
            let version = random_version(&mut rng, count);
            let tree = version.flatten();
            let (mut walked, mut flattened) = (Trace::default(), Trace::default());
            walk_scene(&version, None, &mut walked);
            walk_scene(&SceneVersion::from_tree(&tree), None, &mut flattened);
            // The one node that holds the tree, at no offset, wraps it.
            assert_eq!(
                flattened.log.first().map(String::as_str),
                Some("offset Offset { dx: 0.0, dy: 0.0 }"),
                "case {case}"
            );
            assert_eq!(
                flattened.log.last().map(String::as_str),
                Some("exit"),
                "case {case}"
            );
            let inside = &flattened.log[1..flattened.log.len() - 1];
            assert_eq!(walked.log, inside, "case {case}");
        }
    }

    /// Where each chunk of a tree lands on the surface, read from the uncut
    /// walk of its one-node version: the transforms it accumulates, each follower at the
    /// transform it resolves, and the clips above, as bounding boxes. `None`
    /// for a chunk nothing of which is shown.
    #[derive(Default)]
    struct Landing {
        state: Vec<(Matrix4, Option<Rect<f64>>, bool)>,
        chunks: Vec<(u64, Option<Rect<f64>>)>,
    }

    impl SceneVisitor for Landing {
        fn enter(&mut self, site: Site<'_>, item: &Item<'_>) -> Step {
            use flui_layer::Layer;
            let (ctm, clip, hidden) =
                self.state
                    .last()
                    .copied()
                    .unwrap_or((Matrix4::IDENTITY, None, false));
            let translated = |offset: flui_foundation::geometry::Offset| {
                ctm * Matrix4::translation(offset.dx, offset.dy, 0.0)
            };
            let mut next = (ctm, clip, hidden);
            let commands = match item {
                Item::Chunk(chunk) => Some(chunk.commands()),
                Item::Layer(Layer::Picture(picture)) => Some(picture.picture()),
                _ => None,
            };
            if let Some(commands) = commands {
                let landed = commands
                    .bounds()
                    .map(|bounds| ctm.transform_rect(&bounds))
                    .and_then(|bounds| match clip {
                        Some(clip) => bounds.intersect(&clip),
                        None => Some(bounds),
                    })
                    .filter(|_| !hidden);
                self.chunks.push((commands.fingerprint(), landed));
            } else {
                match item {
                    Item::Placed(offset) => next.0 = translated(offset.offset()),
                    Item::Layer(Layer::Transform(transform)) => {
                        next.0 = ctm * transform.transform();
                    }
                    Item::Layer(Layer::Follower(_)) => match site.follower_transform() {
                        Some(transform) => next.0 = ctm * transform,
                        None => next.2 = true,
                    },
                    Item::Layer(Layer::ClipRect(rect)) if rect.is_clipping() => {
                        let bounds = ctm.transform_rect(&rect.bounds());
                        next.1 = match clip {
                            Some(clip) => clip.intersect(&bounds),
                            None => Some(bounds),
                        };
                        next.2 |= next.1.is_none();
                    }
                    Item::Layer(layer) => next.0 = translated(layer.local_translation()),
                    Item::Chunk(_) => {}
                }
            }
            self.state.push(next);
            Step::Descend
        }

        fn exit(&mut self, _site: Site<'_>, _item: &Item<'_>) {
            self.state.pop();
        }
    }

    /// The chunks a walk enters, by the fingerprint of their commands: a
    /// version and the tree it flattens to hold copies of one recording.
    #[derive(Default)]
    struct Entered(Vec<u64>);

    impl SceneVisitor for Entered {
        fn enter(&mut self, _site: Site<'_>, item: &Item<'_>) -> Step {
            if let Item::Chunk(chunk) = item {
                self.0.push(chunk.commands().fingerprint());
            }
            Step::Descend
        }

        fn exit(&mut self, _site: Site<'_>, _item: &Item<'_>) {}
    }

    fn meets(a: Rect<f64>, b: Rect<f64>) -> bool {
        a.left() <= b.right()
            && b.left() <= a.right()
            && a.top() <= b.bottom()
            && b.top() <= a.bottom()
    }

    /// A walk culled by a damage rect enters every chunk the flattened tree
    /// lands in that rect, over random trees of boundaries, transforms,
    /// rotations, clips, leaders and followers and random damage; the
    /// landings come from the flattened tree's uncut walk, not from the version's geometry.
    #[test]
    fn a_culled_walk_enters_every_chunk_its_damage_meets() {
        let mut skipped = 0_usize;
        for case in 0..2_000_u64 {
            let mut rng =
                Rng(0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
            let count = 1 + rng.below(6);
            let version = random_version(&mut rng, count);
            let tree = version.flatten();
            let mut landing = Landing::default();
            walk_scene(&SceneVersion::from_tree(&tree), None, &mut landing);
            let damage = Rect::from_xywh(
                rng.signed(150.0) + 150.0,
                rng.signed(150.0) + 150.0,
                1.0 + rng.signed(40.0).abs(),
                1.0 + rng.signed(40.0).abs(),
            );
            let mut culled = Entered::default();
            walk_scene(&version, Some(damage), &mut culled);
            for &(chunk, landed) in &landing.chunks {
                let entered = culled.0.contains(&chunk);
                if let Some(landed) = landed
                    && meets(landed, damage)
                {
                    assert!(
                        entered,
                        "case {case}: a chunk landing at {landed:?} skipped under {damage:?}"
                    );
                }
                skipped += usize::from(!entered);
            }
        }
        assert!(
            skipped > 0,
            "no walk skipped a chunk, so the cull was never tested"
        );
    }

    /// A blur over a slot draws past the chunk under it: a damage beside the
    /// chunk, inside the blur's reach, enters it; one past that reach does not.
    #[test]
    fn a_culled_walk_enters_a_slot_whose_blur_reaches_the_damage() {
        use flui_layer::{
            BoundaryContent, Effect, ImageFilterLayer, Placement, SceneOp, SceneOwner,
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let child = writer.mint_node();
        let version = writer.next_content_version().expect("a version");
        let mut own = BoundaryContent::builder();
        own.chunk(square(3, version, (0.0, 0.0)));
        writer.push(SceneOp::Publish {
            node: child,
            content: std::sync::Arc::new(own.finish()),
        });
        writer.push(SceneOp::Place {
            node: child,
            placement: Placement::try_new(flui_foundation::geometry::Offset::new(100.0, 100.0))
                .expect("a finite offset"),
        });
        let mut content = BoundaryContent::builder();
        content.push_effect(
            Effect::from(ImageFilterLayer::new(
                flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(
                    4.0,
                )),
            )),
            flui_foundation::RenderId::new(2),
            0,
        );
        content.slot(child);
        content.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: std::sync::Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("a blurred slot applies");
        let version = owner.current();
        let walk = |damage: Rect<f64>| {
            let mut entered = Entered::default();
            walk_scene(version, Some(damage), &mut entered);
            entered.0.len()
        };
        // The square spans 100..110; the blur spreads it a few pixels.
        assert_eq!(
            walk(Rect::from_xywh(112.0, 104.0, 2.0, 2.0)),
            1,
            "inside the blur"
        );
        assert_eq!(
            walk(Rect::from_xywh(200.0, 104.0, 2.0, 2.0)),
            0,
            "past the blur"
        );
    }

    /// A partial frame's walk enters the boundaries its damage can reach
    /// and skips the rest: over a row of a hundred boundaries, a damage
    /// rect over one of them enters as many nodes as over ten.
    #[test]
    fn a_partial_walk_enters_only_the_boundaries_its_damage_reaches() {
        use flui_layer::{BoundaryContent, Placement, SceneOp, SceneOwner};
        let entered = |row: usize| {
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let root = writer.current().root();
            let children: Vec<SceneNodeId> = (0..row).map(|_| writer.mint_node()).collect();
            let mut content = BoundaryContent::builder();
            for &child in &children {
                content.slot(child);
            }
            for (index, &child) in children.iter().enumerate() {
                let mut own = BoundaryContent::builder();
                let version = writer.next_content_version().expect("a version");
                own.chunk(square(index + 2, version, (0.0, 0.0)));
                writer.push(SceneOp::Publish {
                    node: child,
                    content: std::sync::Arc::new(own.finish()),
                });
                writer.push(SceneOp::Place {
                    node: child,
                    placement: Placement::try_new(flui_foundation::geometry::Offset::new(
                        12.0 * index as f64,
                        0.0,
                    ))
                    .expect("a finite offset"),
                });
            }
            writer.push(SceneOp::Publish {
                node: root,
                content: std::sync::Arc::new(content.finish()),
            });
            owner
                .apply(flui_layer::SurfaceKey {
                    size: (2_000, 100),
                    generation: flui_foundation::SurfaceGeneration::ZERO,
                })
                .expect("a row applies");
            let version = owner.current();
            let (mut whole, mut partial) = (Trace::default(), Trace::default());
            walk_scene(version, None, &mut whole);
            // Over the third boundary alone, clear of its neighbours' edges.
            let damage = Rect::from_xywh(25.0, 2.0, 6.0, 6.0);
            walk_scene(version, Some(damage), &mut partial);
            (whole.entered, partial.entered)
        };
        let (ten_whole, ten) = entered(10);
        let (hundred_whole, hundred) = entered(100);
        assert_eq!(
            (ten_whole, hundred_whole),
            (21, 201),
            "a whole walk enters every node and chunk"
        );
        assert_eq!(
            ten, hundred,
            "the damage reaches the same boundaries in both rows"
        );
        assert_eq!(ten, 3, "the root, the damaged boundary and its chunk");
    }

    /// A partial frame's walk replays only the chunks of a boundary its
    /// damage can reach: over a row of ten or a hundred squares painted into
    /// one boundary, a damage rect over the third replays that square alone.
    /// A chunk under an effect is culled through it: a translated square
    /// lands where the translation moves it, and a blurred one reaches as far
    /// as the blur spreads it.
    #[test]
    fn a_partial_walk_replays_only_the_chunks_its_damage_reaches() {
        use flui_layer::{
            BoundaryContent, Effect, ImageFilterLayer, SceneOp, SceneOwner, TransformLayer,
        };
        let replayed = |row: usize, damage: Rect<f64>| {
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let root = writer.current().root();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            for index in 0..row {
                content.chunk(square(index + 2, version, (12.0 * index as f64, 0.0)));
            }
            // Drawn at 0..10, moved to 300..310.
            content.push_effect(
                Effect::from(TransformLayer::at_rest(Matrix4::translation(
                    300.0, 0.0, 0.0,
                ))),
                flui_foundation::RenderId::new(row + 2),
                0,
            );
            content.chunk(square(row + 3, version, (0.0, 0.0)));
            content.pop_effect();
            // Drawn at 400..410, spread a few pixels past that by the blur.
            content.push_effect(
                Effect::from(ImageFilterLayer::new(
                    flui_painting::paint::ImageFilter::blur(
                        flui_painting::paint::FilterLength::new(4.0),
                    ),
                )),
                flui_foundation::RenderId::new(row + 4),
                0,
            );
            content.chunk(square(row + 5, version, (400.0, 0.0)));
            content.pop_effect();
            writer.push(SceneOp::Publish {
                node: root,
                content: std::sync::Arc::new(content.finish()),
            });
            owner
                .apply(flui_layer::SurfaceKey {
                    size: (2_000, 100),
                    generation: flui_foundation::SurfaceGeneration::ZERO,
                })
                .expect("a row applies");
            let mut entered = Entered::default();
            walk_scene(owner.current(), Some(damage), &mut entered);
            entered.0.len()
        };
        // Over the third square alone, clear of its neighbours' edges.
        let third = Rect::from_xywh(25.0, 2.0, 6.0, 6.0);
        assert_eq!(replayed(10, third), 1, "the third of ten squares");
        assert_eq!(replayed(100, third), 1, "the third of a hundred squares");
        let clear = Rect::from_xywh(1_000.0, 2.0, 4.0, 4.0);
        assert_eq!(replayed(10, clear), 0, "a damage clear of every square");
        assert_eq!(
            replayed(0, Rect::from_xywh(302.0, 2.0, 4.0, 4.0)),
            1,
            "the square its transform moves under the damage"
        );
        assert_eq!(
            replayed(0, Rect::from_xywh(2.0, 2.0, 4.0, 4.0)),
            0,
            "not where the square was drawn before its transform"
        );
        assert_eq!(
            replayed(0, Rect::from_xywh(412.0, 2.0, 2.0, 2.0)),
            1,
            "beside the blurred square, inside the blur's reach"
        );
    }

    /// A partial frame's walk over one boundary of many chunks tests its
    /// cull a block of chunks at a time: over a grid of a hundred or of ten
    /// thousand squares painted into one boundary, a damage rect over one
    /// square replays that square alone, and the reaches the walk tests grow
    /// with the levels of blocks, not with the squares.
    #[test]
    fn a_partial_walk_over_one_boundary_tests_blocks_not_every_chunk() {
        use flui_layer::{BoundaryContent, SceneOp, SceneOwner};
        let walked = |side: usize| {
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let root = writer.current().root();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            for index in 0..side * side {
                let at = (12.0 * (index % side) as f64, 12.0 * (index / side) as f64);
                content.chunk(square(index + 2, version, at));
            }
            writer.push(SceneOp::Publish {
                node: root,
                content: std::sync::Arc::new(content.finish()),
            });
            owner
                .apply(flui_layer::SurfaceKey {
                    size: (1_200, 1_200),
                    generation: flui_foundation::SurfaceGeneration::ZERO,
                })
                .expect("a grid applies");
            let mut entered = Entered::default();
            // Over the square in the second row and column, clear of its
            // neighbours' edges.
            let damage = Rect::from_xywh(14.0, 14.0, 6.0, 6.0);
            let tested = walk_scene(owner.current(), Some(damage), &mut entered);
            (entered.0.len(), tested)
        };
        let (small, small_tested) = walked(10);
        let (large, large_tested) = walked(100);
        assert_eq!((small, large), (1, 1), "the damaged square alone");
        assert!(
            large_tested <= 2 * small_tested,
            "a hundred times the squares tests {large_tested} reaches, \
             against {small_tested} for a hundred"
        );
    }
}
