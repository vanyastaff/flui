//! What records a scene into the frame's IR while [`walk`](super::walk) visits it: the one
//! recorder of a window, a popup and a capture, and what a frame left out.

use flui_foundation::{LayerFault, LeftOut, RasterCounters, geometry::Rect};
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, CrossingLayer, EntryAddress, Layer, PlanePart,
    PopupView, SceneVersion, TransformLayer,
};
use flui_painting::DisplayList;
use flui_painting::paint::Clip;

use super::{
    dispatcher::LayerDispatcher,
    routing::dispatch_commands,
    walk::{Item, SceneVisitor, Site, Step, WalkScratch, address, walk_scene_with_scratch},
};
use crate::{
    Error, Result,
    painter::{Above, ChunkScope, ChunkStart, HeldPicture},
    record::{
        budget::ScopeFault,
        cache::{CachePolicy, ChunkOrigin, ChunkSlot},
        compositor::GroupHalf,
        fault::{ErrorScope, error_scope},
    },
};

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
#[cfg(feature = "testing")]
pub(crate) fn record_scene(
    scene: &SceneVersion,
    cull: Option<Rect<f64>>,
    reads: CachePolicy,
    backend: &mut LayerDispatcher<'_>,
) -> Result<RasterCounters> {
    let mut left_out = LeftOutTally::default();
    let mut counters = record_pass(scene, None, cull, reads, backend, &mut left_out)?;
    left_out.write_into(&mut counters);
    Ok(counters)
}

/// As [`record_scene`], in full, of what the surface of `scene` shows: its window, or the page of
/// one of its popups.
pub(crate) fn record_surface(
    scene: &flui_layer::Scene,
    reads: CachePolicy,
    backend: &mut LayerDispatcher<'_>,
) -> Result<RasterCounters> {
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
    first: Option<(Option<EntryAddress>, LeftOut)>,
}

impl LeftOutTally {
    /// Notes the list or layer at `site` left out for `kind`; `bounds`
    /// answers where, in the frame's device pixels, this pass left it out.
    fn note(
        &mut self,
        site: Option<EntryAddress>,
        kind: LayerFault,
        bounds: impl FnOnce() -> Rect<i32>,
    ) {
        // A site no pass left out before counts; a node's own site has no
        // address and counts each time.
        if site.is_none_or(|at| self.sites.insert(at)) {
            self.count = self.count.saturating_add(1);
        }
        match &mut self.first {
            None => self.first = Some((site, LeftOut::new(kind, bounds()))),
            Some((first, left_out)) if site.is_some() && *first == site => {
                left_out.bounds = union_of_pixels(left_out.bounds, bounds());
            }
            Some(_) => {}
        }
    }

    /// Sets the frame's count and first region on `counters`.
    pub(crate) fn write_into(self, counters: &mut RasterCounters) {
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
    reads: CachePolicy,
    backend: &mut LayerDispatcher<'_>,
    left_out: &mut LeftOutTally,
) -> Result<RasterCounters> {
    backend.painter_mut().evict_retired_scene_nodes(scene);
    backend.painter_mut().forget_gone_filters(scene);
    backend.painter_mut().end_mesh_surfaces();
    // Where the page lies on the surface, and the layer it is under; `None` for a popup the scene
    // holds no page of, whose surface is empty.
    let page = match popup {
        None => None,
        Some(view) => {
            let Some((under, layer)) = scene.popup(view.popup()) else {
                return Ok(RasterCounters::default());
            };
            // The walk starts inside this node, so its visit does not say what the node holds now.
            if let Some(node) = scene.node(under.node) {
                backend
                    .painter_mut()
                    .sync_scene_node(under.node, node.content());
            }
            let placed = TransformLayer::at_rest(view.to_surface(layer.page().min));
            Some((under, Layer::from(placed), layer.page()))
        }
    };
    let cull = match page {
        None => Some(cull.unwrap_or_else(|| backend.painter().viewport_bounds())),
        Some(_) => None,
    };
    backend.painter_mut().back_native_views();
    let surfaces = MeshSurfaceScope(backend);
    let mut scratch = surfaces.0.painter_mut().take_walk_scratch();
    let mut recorder = Recorder {
        backend: &mut *surfaces.0,
        error: None,
        counters: RasterCounters::default(),
        reads,
        left_out,
        cull,
    };
    if let Some((_, placed, _)) = &page {
        recorder.backend.enter_layer(placed);
    }
    let under = page.as_ref().map(|(under, ..)| *under);
    let cull_tests = walk_scene_with_scratch(scene, under, cull, &mut scratch, &mut recorder);
    if let Some((_, placed, _)) = &page {
        recorder.backend.flush_active_transform();
        recorder.backend.exit_layer(placed);
    }
    if let (Some(view), Some((_, _, page))) = (popup, &page) {
        recorder.record_over_page(scene, view, *page, &mut scratch);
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

/// The visitor of one pass: it records what the walk enters, and stops at the frame's first error.
struct Recorder<'a, 'b> {
    backend: &'a mut LayerDispatcher<'b>,
    error: Option<Error>,
    counters: RasterCounters,
    reads: CachePolicy,
    left_out: &'a mut LeftOutTally,
    /// What the pass is culled by, in the pixels of the window; `None` for the page of a popup.
    cull: Option<Rect<f64>>,
}
impl Recorder<'_, '_> {
    /// Records what is drawn over the popups on the page of `view`'s, which is laid out over
    /// `page`, and cuts it to the page: the room its surface has around that is the window's to
    /// show (ADR-0536 §5).
    fn record_over_page(
        &mut self,
        scene: &SceneVersion,
        view: &PopupView,
        page: Rect<f64>,
        scratch: &mut WalkScratch,
    ) {
        let to_surface = view.to_surface(page.min);
        let (left, top) = to_surface.transform_point(page.left(), page.top());
        let (right, bottom) = to_surface.transform_point(page.right(), page.bottom());
        let shown = Rect::from_ltrb(left, top, right, bottom);
        for (over, to_page) in scene.over_popup(view.popup()) {
            if self.error.is_some() {
                return;
            }
            // The walk starts inside the node here too.
            if let Some(node) = scene.node(over.node) {
                let painter = self.backend.painter_mut();
                painter.sync_scene_node(over.node, node.content());
            }
            let around = [
                Layer::from(ClipRectLayer::new(shown, Clip::HardEdge)),
                Layer::from(TransformLayer::at_rest(view.page_to_surface() * to_page)),
            ];
            for layer in &around {
                self.backend.enter_layer(layer);
            }
            walk_scene_with_scratch(scene, Some(over), None, scratch, self);
            self.backend.flush_active_transform();
            for layer in around.iter().rev() {
                self.backend.exit_layer(layer);
            }
        }
    }

    /// Notes the list or layer at `site` left out for `fault`, `local`
    /// its bounds where the painter stands now. When an unregistered
    /// external texture caused the fault, records its bounds on the
    /// registry so registering that id owes them to the slot's damage
    /// tracker (ADR-0463 §3).
    fn leave_out(&mut self, site: Site<'_>, fault: ScopeFault, local: Option<Rect<f64>>) {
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
    fn refuse(&mut self, scope: &mut ChunkScope, error: Error) {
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
        let kind = LayerFault::Panicked;
        self.left_out.note(site.key(), kind, || bounds);
        false
    }

    /// Records `chunk`, or replays the recording the cache keeps of it.
    fn record_chunk(&mut self, site: Site<'_>, chunk: &Chunk) {
        let painter = self.backend.painter_mut();
        let above = painter.go_beneath(chunk.commands());
        let ChunkStart::Record(scope) = painter.begin_chunk(chunk, self.reads) else {
            self.counters.recording_cache_hits =
                self.counters.recording_cache_hits.saturating_add(1);
            self.come_up(above);
            return;
        };
        let drawn_at = site.key().filter(|_| chunk.draws_a_native_view());
        self.backend.painter_mut().draw_native_views_of(drawn_at);
        dispatch_commands(chunk.commands(), self.backend);
        self.backend.painter_mut().draw_native_views_of(None);
        let origin = match site {
            Site::Entry(version, at) => version.node(at.node).map(|node| ChunkOrigin {
                slot: ChunkSlot {
                    node: at.node,
                    owner: chunk.owner(),
                    ordinal: chunk.ordinal(),
                },
                content: node.content(),
            }),
            Site::Node(..) => None,
        };
        let bounds = chunk.commands().bounds();
        match scope.finish(self.backend.painter_mut(), origin) {
            None => {
                self.counters.chunks_recorded = self.counters.chunks_recorded.saturating_add(1);
                self.backend.painter_mut().note_recorded_chunk(bounds);
            }
            Some(fault) => self.leave_out(site, fault, bounds),
        }
        self.come_up(above);
    }

    /// Records `list`, of which no recording is kept, in a scope of its own (ADR-0463 §1).
    fn record_list(&mut self, site: Site<'_>, list: &DisplayList) {
        let above = self.backend.painter_mut().go_beneath(list);
        let scope = self.backend.painter_mut().begin_list();
        dispatch_commands(list, self.backend);
        match scope.finish(self.backend.painter_mut(), None) {
            None => (self.backend.painter_mut()).note_recorded_chunk(list.bounds()),
            Some(kind) => self.leave_out(site, kind, list.bounds()),
        }
        self.come_up(above);
    }

    /// Puts back the panes a list was recorded beneath, if it was.
    fn come_up(&mut self, above: Option<Above>) {
        if let Some(above) = above {
            self.backend.painter_mut().come_up(above);
        }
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
                self.record_list(site, picture.picture());
                return Step::Descend;
            }
            Layer::PictureMotion(layer) => {
                let at = self.backend.painter_mut().track_time();
                self.record_list(site, &layer.picture_at(at));
                return Step::SkipSubtree;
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
                let at = self.backend.painter_mut().track_time();
                let (filter, lens) = (layer.filter_at(at), layer.lens_at(at));
                match self.backend.painter_mut().record_backdrop_filter(
                    layer.bounds(),
                    &filter,
                    layer.blend_mode(),
                    layer.group(),
                    lens.as_ref(),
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

    /// Records the layer at `site` and what is under it as the two halves of a layer that holds a
    /// native view (ADR-0577 §2), where it is drawn aside; `false` where it is recorded as any
    /// other.
    fn record_halves(&mut self, site: Site<'_>, item: &Item<'_>) -> bool {
        let (Site::Entry(version, at), Item::Layer(layer)) = (site, item) else {
            return false;
        };
        if !self.backend.painter().native_views().halve(at) || !self.backend.draws_aside(layer) {
            return false;
        }
        for half in [GroupHalf::Covered, GroupHalf::Drawn] {
            self.backend.painter_mut().begin_half(half);
            if self.enter(site, item) == Step::Descend {
                // Culled as the walk around it, whose room is in use.
                let mut scratch = WalkScratch::default();
                walk_scene_with_scratch(version, Some(at), self.cull, &mut scratch, self);
                self.exit(site, item);
            }
            self.backend.painter_mut().end_half();
        }
        true
    }

    /// Records the planes of the space at `site` in their parts, by the place of each (ADR-0591 §2);
    /// `false` where it is no space of planes that cross.
    ///
    /// A plane seen through a camera is a picture, which is recorded once and shown in each part. Any other is
    /// recorded for each: it is drawn among what is around it, in no pass of its own.
    fn record_crossing(&mut self, site: Site<'_>, item: &Item<'_>) -> bool {
        let (Site::Entry(version, at), Item::Layer(Layer::Crossing(space))) = (site, item) else {
            return false;
        };
        let Some(node) = version.node(at.node).filter(|_| space.is_space()) else {
            return false;
        };
        let content = node.content();
        let end = content.scope_end(at.entry.get());
        let (mut pictures, mut parts) = (Vec::new(), Vec::new());
        let mut next = at.entry.get() + 1;
        while next < end {
            let plane = address(at.node, next);
            next = content.scope_end(next);
            match content.effect_layer(plane.entry) {
                Some(Layer::Crossing(layer)) if !layer.is_space() => {
                    let picture = self.picture_of(content, plane, layer);
                    parts.extend(layer.parts().iter().map(|part| (pictures.len(), part)));
                    pictures.push((plane, picture));
                }
                _ => debug_assert!(false, "BUG: a space of planes holds a plane alone"),
            }
        }
        parts.sort_by_key(|(_, part)| part.place());
        // The room of the walk around this one is in use.
        let mut scratch = WalkScratch::default();
        let mut held_texels = 0.0;
        for (n, &(at, part)) in parts.iter().enumerate() {
            let (plane, picture) = &mut pictures[at];
            if matches!(picture, PlanePicture::Unrecorded(_))
                && held_texels >= self.backend.painter().most_held_texels()
            {
                *picture = PlanePicture::None;
            }
            if let PlanePicture::Unrecorded(shown) = *picture {
                self.backend.painter_mut().begin_picture(shown);
                walk_scene_with_scratch(version, Some(*plane), self.cull, &mut scratch, self);
                self.backend.flush_active_transform();
                let held = self.backend.painter_mut().end_picture();
                held_texels += held.as_ref().map_or(0.0, HeldPicture::texels);
                *picture = PlanePicture::Held(held);
            }
            let clips = part.clips().iter().cloned().map(Layer::from);
            let clips: Vec<_> = clips.collect();
            for clip in &clips {
                self.backend.enter_layer(clip);
            }
            match picture {
                PlanePicture::Held(Some(held)) => self.backend.painter_mut().show_picture(held),
                PlanePicture::Held(None) => {}
                PlanePicture::Unrecorded(_) => {
                    unreachable!("BUG: a picture is recorded before its first part")
                }
                // Culled as the walk around it: glass on the plane would read ink that shows nowhere, and
                // a change of that ink damages nothing.
                PlanePicture::None => {
                    walk_scene_with_scratch(version, Some(*plane), self.cull, &mut scratch, self);
                    self.backend.flush_active_transform();
                }
            }
            for clip in clips.iter().rev() {
                self.backend.exit_layer(clip);
            }
            let is_the_last = parts[n + 1..].iter().all(|(later, _)| *later != at);
            if let (true, PlanePicture::Held(Some(held))) = (is_the_last, &pictures[at].1) {
                held_texels -= held.texels();
            }
        }
        for (_, picture) in pictures {
            if let PlanePicture::Held(Some(held)) = picture {
                self.backend.painter_mut().forget_picture(held);
            }
        }
        true
    }

    /// Whether the plane at `at`, which `layer` shows in parts, is recorded once for all of them.
    fn picture_of(
        &self,
        content: &BoundaryContent,
        at: EntryAddress,
        layer: &CrossingLayer,
    ) -> PlanePicture {
        let painter = self.backend.painter();
        let first = at.entry.get() + 1;
        let under = address(at.node, first);
        let is_alone = content.scope_end(first) == content.scope_end(at.entry.get());
        let clips = || layer.parts().iter().flat_map(PlanePart::clips);
        let is_a_picture = is_alone
            // Such a part is a layer of its own, whose items do not reach the picture of another.
            && !clips().any(|clip| clip.clip_behavior().saves_layer())
            && (content.effect_layer(under.entry))
                .is_some_and(|layer| painter.makes_a_picture(layer))
            // The plane is composited in two halves then (ADR-0577 §2).
            && !painter.native_views().halve(under);
        if !is_a_picture {
            return PlanePicture::None;
        }
        PlanePicture::Unrecorded(layer.over_its_parts())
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
        if self.record_halves(site, item) || self.record_crossing(site, item) {
            return Step::SkipSubtree;
        }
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
                self.record_chunk(site, chunk);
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
/// How the parts of a plane are drawn ([`Recorder::record_crossing`]).
enum PlanePicture {
    /// Each is recorded anew.
    None,
    /// They show one picture, which is to be recorded; the box holds them all, where all are cut.
    Unrecorded(Option<Rect<f64>>),
    /// They show this one, or nothing.
    Held(Option<HeldPicture>),
}

/// Ends the walk's mesh surfaces on every exit: one a panic left open gives the frame's
/// recording back, and a surface no scene took goes (ADR-0438).
struct MeshSurfaceScope<'a, 'b>(&'a mut LayerDispatcher<'b>);
impl Drop for MeshSurfaceScope<'_, '_> {
    fn drop(&mut self) {
        self.0.painter_mut().end_mesh_surfaces();
    }
}

/// Warns once for a frame that left anything out, with the count and the
/// first region (ADR-0463 §4); a frame that left nothing out says nothing.
pub(crate) fn report_left_out(counters: &RasterCounters) {
    if counters.chunks_left_out != 0 {
        tracing::warn!(
            event = "frame_left_out",
            left_out = counters.chunks_left_out,
            first = ?counters.first_left_out,
            "the frame left out display lists or effect layers that faulted; the rest drew"
        );
    }
}
