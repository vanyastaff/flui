//! The frame protocol a window slot and the headless retained
//! capture share (ADR-0087 §4): the damage owed, the retained target that
//! holds the last frame, and the sequence that turns a [`crate::frame::damage::FramePlan`] into
//! GPU work — pick the target, clear it unless the frame is partial, record
//! the content, blit a retained frame to the surface, commit.
//!
//! Only the steps that genuinely differ between a swapchain and a readback
//! texture ([`crate::frame::protocol::FrameSteps`]) live with each caller; everything a readback test
//! pins about partial frames runs through this one implementation.

use crate::device::domain::DeviceDomain;
use flui_foundation::geometry::Rect;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::frame::damage::{DamageTracker, FramePlan, OverlayCover, OwedDamage, plan_frame};
use crate::frame::outcome::RedrawOwed;
use crate::frame::present_damage::PresentDamage;
use crate::frame::region_cost::RegionShape;
use crate::frame::retained_target::RetainedTarget;
use crate::painter::overlay_marks::{OverlayDamage, OverlayEncoded};
use flui_foundation::{DebugOverlays, PopupId, RasterStep};

pub use flui_foundation::RasterCounters;

/// Records one frame's content into `painter`: resets the per-frame
/// state and walks the scene, once for a full frame and once per rect of
/// the region `partial` redraws. Each pass opens
/// with `damage::begin_partial` (its rect's scissor and the clear inside
/// it) and walks the scene culled by its own rect. Answers what its walk
/// and recording did.
///
/// A window slot's swapchain frame and the crate's headless retained
/// capture both record through this, so the partial-frame protocol a
/// readback test pins is the one the swapchain path runs. Submitting the
/// painter's batches stays with the caller. `reads` says whether the walk
/// may replay kept recordings. `clear` is what a partial frame's pass clears
/// its rect to, the colour the caller's full clear writes.
pub(crate) fn record_frame_content(
    painter: &mut crate::painter::FramePainter,
    scene: &flui_layer::Scene,
    partial: Option<&flui_layer::Region>,
    reads: crate::record::cache::CachePolicy,
    clear: crate::device::clear::ClearColor,
) -> Result<RasterCounters> {
    let _phase = crate::device::phases::trace_span(RasterStep::Record).entered();
    let started = web_time::Instant::now();
    let recorded = record_passes(painter, scene, partial, reads, clear);
    painter
        .content_phases_mut()
        .since(RasterStep::Record, started);
    let recorded = recorded?;
    crate::layers::recorder::report_left_out(&recorded);
    Ok(recorded)
}

/// Walks `scene` for `FramePlan::RetainedOverlay` inside `RasterStep::Overlay` to
/// collect `LAYER_BOUNDS` marks without emitting a `RasterStep::Record` span,
/// charging `content_phases`, tainting the frame's GPU error scope, or mutating
/// `RecordingCache` (ADR-0459 §4).
pub(crate) fn inspect_scene_overlay_marks(
    painter: &mut crate::painter::FramePainter,
    scene: &flui_layer::Scene,
) -> Result<()> {
    let domain = Arc::clone(painter.domain());
    let diverted = domain.frame_errors().divert();
    let saved_reports = painter.snapshot_report_counters();
    let walk_result = {
        let mut backend = crate::layers::dispatcher::LayerDispatcher::new(painter);
        backend.painter_mut().begin_frame_in_scope();
        crate::layers::recorder::record_surface(
            scene,
            crate::record::cache::CachePolicy::Bypass,
            &mut backend,
        )
    };
    painter.discard_dry_walk_reports(saved_reports);
    if diverted.close().is_some() {
        return Err(Error::InvalidRenderTarget {
            reason: "debug overlay scene inspection raised a GPU error",
        });
    }
    walk_result.map(|_| ())
}

/// [`record_frame_content`]'s walks.
fn record_passes(
    painter: &mut crate::painter::FramePainter,
    scene: &flui_layer::Scene,
    partial: Option<&flui_layer::Region>,
    reads: crate::record::cache::CachePolicy,
    clear: crate::device::clear::ClearColor,
) -> Result<RasterCounters> {
    use crate::layers::dispatcher::LayerDispatcher;

    let Some(region) = partial else {
        let mut backend = LayerDispatcher::new(painter);
        // Reset per-frame clip/transform/opacity/layer state so that
        // partial-damage scissors from frame N cannot leak into frame N+1.
        backend.painter_mut().begin_frame_in_scope();
        backend.painter_mut().clear_missing_textures();
        return crate::layers::recorder::record_surface(scene, reads, &mut backend);
    };
    let mut recorded = RasterCounters::default();
    // A list two damage rects reach is one list left out of the frame.
    let mut left_out = crate::layers::recorder::LeftOutTally::default();
    for (pass, &rect) in (0_u32..).zip(region.rects()) {
        // A dispatcher per pass: its Drop calls flush_active_transform(),
        // which balances any deferred lazy-coalescing save left by
        // `with_transform`, so the reset below finds the stacks balanced
        // and the next pass starts from no scissor but its own.
        {
            let mut backend = LayerDispatcher::new(painter);
            backend.painter_mut().begin_frame_in_scope();
            backend.painter_mut().begin_region_pass(pass);
            // The walk culls by the whole pixels the scissor admits: a
            // boundary that reaches only the edge pixel still draws its share
            // of that pixel, which the clear wiped.
            let redrawn = crate::frame::damage::begin_partial(backend.painter_mut(), rect, clear);
            tracing::trace!(
                left = rect.left(),
                top = rect.top(),
                right = rect.right(),
                bottom = rect.bottom(),
                "Damage scissor applied"
            );
            // Depth-first traversal of the scene. Backdrop-filter and
            // advanced-blend passes read from `render_texture`, which always
            // has COPY_SRC here: the swapchain image when the surface offers
            // it, the retained target (created with it) otherwise. A
            // version's walk skips the boundaries and chunks this rect cannot
            // reach.
            recorded += crate::layers::recorder::record_pass(
                scene.version(),
                scene.popup(),
                Some(redrawn),
                reads,
                &mut backend,
                &mut left_out,
            )?;
        }
        painter.end_region_pass();

        recorded.region_passes = recorded.region_passes.saturating_add(1);
    }
    left_out.write_into(&mut recorded);
    Ok(recorded)
}

/// The parts of a frame that depend on where it is presented.
pub(crate) trait FrameSteps {
    /// Records and encodes the frame's content into `(view, texture)`;
    /// `retained` says the target is the retained texture rather than the
    /// surface, `partial` how a partial frame redraws its region, `reads`
    /// whether it may replay kept recordings. Answers what the walk and the
    /// recording did.
    ///
    /// # Errors
    /// The content pass's failure, which is the frame's.
    fn content(
        &mut self,
        view: &wgpu::TextureView,
        texture: &wgpu::Texture,
        retained: bool,
        partial: Option<&flui_layer::Region>,
        reads: crate::record::cache::CachePolicy,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> Result<RasterCounters>;

    /// Copies the whole retained texture onto the surface's view.
    fn blit(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>>;

    /// Transfers all prepared ownership with the complete ordered frame.
    fn submit(
        &mut self,
        encoder: crate::device::encoder::FrameEncoder,
        permits: crate::device::domain::SubmissionPermits,
    ) -> Result<()>;

    /// The frame's work was submitted and no fault was captured: what the
    /// frame admitted for later frames is kept (ADR-0473 §2).
    fn committed(&mut self);

    /// Drops the recordings the painter keeps for later frames, as a raster
    /// panic does (ADR-0304 §10): called while the frame unwinds.
    fn unwound(&mut self);

    /// Resets frame-local state on success, error and unwind.
    fn finish(&mut self);

    /// The memory ledger the retained images are charged to.
    fn ledger(&mut self) -> &mut crate::resources::memory::MemoryLedger;

    /// Walks the scene on an unchanged retained frame (`FramePlan::RetainedOverlay`)
    /// inside `RasterStep::Overlay` without encoding draws into the retained target
    /// or mutating `RecordingCache`, so `LAYER_BOUNDS` marks are collected for
    /// an overlay turned on while the window is idle.
    fn inspect_overlays(&mut self) -> Result<()>;

    /// Encodes the post-timestamp untallied debug-overlay pass onto `output`, of the size beside it
    /// (ADR-0459 §4). Any error is logged inside [`crate::blit::SurfaceBlitter`]
    /// and drops only the overlay.
    fn overlay(
        &mut self,
        overlays: DebugOverlays,
        recorded_tint_phase: u8,
        damage: OverlayDamage<'_>,
        output: (FrameOutput<'_>, (u32, u32)),
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> OverlayEncoded;

    /// The painter the content step draws with, which the frame lends its
    /// pass scopes and from which it reads what its content measured.
    fn painter(&mut self) -> &mut crate::painter::FramePainter;
}

/// What measures one frame (ADR-0459) and collects its asynchronous GPU error
/// scopes on browser WebGPU (ADR-0460 §1): the slot's timestamp ring with the
/// epoch it times the frame under, when the slot has one, the slot's scope
/// collector when the device uses error scopes, and the draw's phase clock.
pub(crate) struct FrameMeasure<'a> {
    pub(crate) timestamps: Option<(
        &'a mut crate::device::timestamps::GpuTimestamps,
        flui_foundation::FrameEpoch,
    )>,
    pub(crate) error_scopes: Option<&'a mut crate::device::error_scopes::FrameScopeCollector>,
    pub(crate) clock: &'a mut crate::device::phases::PhaseClock,
}

struct FrameCleanup<'a, S: FrameSteps>(&'a mut S);

impl<S: FrameSteps> Drop for FrameCleanup<'_, S> {
    fn drop(&mut self) {
        // Running while the frame unwinds, before anything catches it.
        if std::thread::panicking() {
            self.0.unwound();
        }
        self.0.finish();
    }
}

pub(crate) use crate::resources::glyph_atlas::FontSource;

/// Where a frame ends: the image it is shown by, and the working format and
/// size its content renders in, which a retained frame's single retained
/// image takes.
#[derive(Clone, Copy)]
pub(crate) struct FrameTarget<'a> {
    /// `None` where the retained image is itself what is shown
    /// ([`FrameProtocol::shown_itself`]): no frame is drawn past it, none is
    /// copied out of it and no overlay is drawn.
    pub(crate) output: Option<FrameOutput<'a>>,
    pub(crate) size: (u32, u32),
    pub(crate) format: wgpu::TextureFormat,
}

/// The image a frame is shown by, a surface's or an offscreen one.
#[derive(Clone, Copy)]
pub(crate) struct FrameOutput<'a> {
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) texture: &'a wgpu::Texture,
}

/// A presentation's damage and its retained target.
///
/// The tracker owns what the presentation's next frames must draw
/// (ADR-0460 §3): [`Self::plan`] reads it, and [`Self::run`] takes it out by
/// move, pays it when the frame commits and gives it back in full otherwise.
#[derive(Debug)]
pub(crate) struct FrameProtocol {
    damage: DamageTracker,
    retained: RetainedTarget,
    /// The time the tracks stand at in the image the damage owed is counted
    /// from ([`Self::include_tracks`]).
    tracks_at: flui_layer::TrackTime,
    /// The version that last changed the page the last frame owed for and the view of it, where it
    /// is a popup's.
    popup_shown: Option<(Option<flui_layer::SceneVersionId>, flui_layer::PopupView)>,
    redraw: flui_layer::RedrawScratch,
    /// The font namespace this presentation's last frame drew with.
    font_source: FontSource,
    /// What the passes of the frame [`Self::begin_frame`] opened did, summed
    /// over each pass that committed (a re-present after a suboptimal
    /// present is a second pass of the same frame); `None` while none has.
    counters: Option<RasterCounters>,
    /// What the last pass that committed left out and the next frame may draw: that frame is
    /// owed in full.
    owes_redraw: Option<RedrawOwed>,
    /// The shape every region is redrawn in whatever it is predicted to cost.
    #[cfg(any(test, feature = "testing"))]
    pinned_shape: Option<RegionShape>,
    /// How the fills of every frame are drawn, whatever they are predicted to cost.
    #[cfg(any(test, feature = "testing"))]
    pinned_fills: Option<crate::record::batches::FillRoute>,
    /// Post-composition debug overlays enabled on this slot (ADR-0459 §4).
    overlays: DebugOverlays,
    /// Colour rotation counter for `DebugOverlays::RECORDED`, advanced after
    /// each committed frame that drew at least one recorded-chunk mark.
    recorded_tint_phase: u8,
}

impl Default for FrameProtocol {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameProtocol {
    /// A protocol whose first frame renders in full.
    pub(crate) fn new() -> Self {
        Self {
            damage: DamageTracker::new(),
            retained: RetainedTarget::default(),
            // The first frame is drawn in full, wherever its tracks stand.
            tracks_at: flui_layer::TrackTime::REST,
            popup_shown: None,
            redraw: flui_layer::RedrawScratch::default(),
            font_source: FontSource::Ordinary,
            counters: None,
            owes_redraw: None,
            #[cfg(any(test, feature = "testing"))]
            pinned_shape: None,
            #[cfg(any(test, feature = "testing"))]
            pinned_fills: None,
            overlays: DebugOverlays::NONE,
            recorded_tint_phase: 0,
        }
    }

    /// A protocol whose retained image is itself what is shown
    /// ([`Self::shown_image`]): its frames run against a [`FrameTarget`] with
    /// no output, by the plan of a target that needs an intermediate.
    pub(crate) fn shown_itself() -> Self {
        Self {
            retained: RetainedTarget::shown_itself(),
            ..Self::new()
        }
    }

    /// The image of a protocol that [is shown itself](Self::shown_itself);
    /// `None` until a frame of it commits.
    pub(crate) fn shown_image(&self) -> Option<&wgpu::TextureView> {
        self.retained.shown()
    }

    /// Sets the post-composition debug overlays for this slot and owes a frame
    /// when they change (ADR-0459 §4).
    pub(crate) fn set_debug_overlays(&mut self, overlays: DebugOverlays) {
        if self.overlays != overlays {
            self.overlays = overlays;
            self.damage.note_overlays_changed();
        }
    }

    /// The post-composition debug overlays currently enabled on this slot.
    pub(crate) const fn debug_overlays(&self) -> DebugOverlays {
        self.overlays
    }

    /// Selects a font namespace before damage planning or frame recording
    /// ([`FramePainter::select_font_source`]). A change of the namespace this
    /// presentation's last frame drew with, or a reset, owes a full repaint,
    /// since the pixels left on screen came from a scene of another namespace
    /// or an earlier load.
    ///
    /// [`FramePainter::select_font_source`]: crate::painter::FramePainter::select_font_source
    pub(crate) fn select_font_source(
        &mut self,
        painter: &mut crate::painter::FramePainter,
        source: FontSource,
        reset_fonts: bool,
    ) {
        painter.select_font_source(source, reset_fonts);
        if self.font_source != source || reset_fonts {
            self.font_source = source;
            self.damage.mark_full(RASTER_RESET);
        }
    }

    /// Marks whole-pixel `rects` owed by newly registered external textures on
    /// this presentation's damage tracker (ADR-0463 §3).
    pub(crate) fn mark_owed_pixel_rects(&mut self, rects: &[Rect<i32>], surface: (u32, u32)) {
        for &rect in rects {
            self.damage.mark_pixel_rect(rect, surface);
        }
    }

    /// Drains any bounds owed by `registry` for `slot` whose missing textures
    /// have now registered and marks them on this presentation's damage
    /// tracker (ADR-0463 §3).
    #[cfg(test)]
    pub(crate) fn apply_external_texture_damage(
        &mut self,
        registry: &mut crate::resources::external_textures::ExternalTextureRegistry,
        slot: Option<crate::executor::SlotId>,
        surface: (u32, u32),
    ) {
        let rects = registry.drain_owed_damage(slot);
        self.mark_owed_pixel_rects(&rects, surface);
    }

    /// Adds the whole pixels `rect` touches on a surface of `surface` to the
    /// damage owed; a rect that is not finite owes a full repaint.
    #[cfg(test)]
    pub(crate) fn mark_dirty(&mut self, rect: Rect<f64>, surface: (u32, u32)) {
        self.damage.mark_dirty(rect, surface);
    }

    /// Owes a full repaint.
    pub(crate) fn mark_full_repaint(&mut self) {
        self.damage.mark_full(RASTER_RESET);
    }

    /// Owes a publication's `damage`: a region rect by rect, a full repaint
    /// for any [`FullReason`](flui_layer::FullReason). Damage switched off
    /// (`Full(DamageOff)`) also keeps the next frame that commits from
    /// replaying kept recordings.
    pub(crate) fn apply_damage(&mut self, damage: flui_layer::DamageRegion) {
        use flui_layer::DamageRegion;
        if crate::record::cache::CachePolicy::for_damage(&damage)
            == crate::record::cache::CachePolicy::Bypass
        {
            self.damage.switch_off();
        }
        match damage {
            DamageRegion::Region(region) => self.damage.mark_region(&region),
            DamageRegion::Unchanged => {}
            DamageRegion::Full(reason) => self.damage.mark_full(reason),
        }
    }

    /// The surface was resized, reconfigured or rebuilt: every pixel is
    /// owed, and the retained target no longer matches what it shows.
    pub(crate) fn surface_changed(&mut self) {
        self.damage
            .mark_full(flui_layer::FullReason::SurfaceChanged);
        self.damage.clear_overlay_cover();
        self.retained.invalidate();
    }

    /// Drops the retained target's texture (its device is gone, or the
    /// surface was released and its memory goes with it).
    pub(crate) fn release_target(&mut self) {
        self.retained.release();
    }

    /// Invalidates the retained image, and lets it go unless it is itself what is shown
    /// (`RetainedTarget::late_fault`), after a late browser
    /// WebGPU error-scope answer reports a fault for an already settled frame,
    /// settles its charge into `ledger` when present, and marks a full repaint
    /// owed (ADR-0460 §1, §3; ADR-0464 §2).
    pub(crate) fn reset_after_late_fault(
        &mut self,
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) {
        self.retained.late_fault();
        if let Some(ledger) = ledger {
            self.retained.settle(ledger);
        }
        self.damage.mark_full(RASTER_RESET);
    }

    /// Hands the charges of the retained images that went to `ledger`.
    pub(crate) fn settle_memory(&mut self, ledger: &mut crate::resources::memory::MemoryLedger) {
        self.retained.settle(ledger);
    }

    /// Forgets the retained images' charges: the ledger that counted them
    /// went with the device.
    pub(crate) fn forget_memory(&mut self) {
        self.retained.forget_charges();
    }

    /// The plan for a frame of `scene` on a target that owns `painter` (the
    /// headless retained capture): `lineage` notes the scene owner it draws,
    /// and the painter's recordings of the one it drew before are dropped;
    /// the damage is closed over the backdrop readers at `size`. A slot of
    /// the context's shared painter notes its lineage in the context
    /// instead, which knows every slot.
    #[cfg(test)]
    pub(crate) fn plan_scene(
        &mut self,
        painter: &mut crate::painter::FramePainter,
        lineage: &mut crate::record::cache::DrawnLineages<()>,
        scene: &flui_layer::Scene,
        size: (u32, u32),
        intermediate_required: bool,
    ) -> FramePlan {
        if let Some(dead) = lineage.draws((), Some(scene.version())) {
            painter.drop_recordings_of(dead);
        }
        let at = painter.track_time();
        self.complete_damage(scene, size, at);
        self.plan(intermediate_required)
    }

    /// Whether the next frame can execute as a partial repaint against the
    /// committed retained target.
    fn can_be_partial(&self) -> bool {
        self.damage.region().is_some() && self.retained.is_valid()
    }

    /// The plan for the next frame: a read of what is owed, which changes
    /// nothing.
    pub(crate) fn plan(&self, intermediate_required: bool) -> FramePlan {
        plan_frame(
            &self.damage,
            self.retained.is_valid(),
            intermediate_required,
        )
    }

    /// Adds to the damage owed for a frame of `scene`, its tracks at `at`, what
    /// no owner's damage holds: what the tracks moved, and all that a filter
    /// or a destination-reading chunk needs drawn again. Called once before
    /// each plan.
    pub(crate) fn complete_damage(
        &mut self,
        scene: &flui_layer::Scene,
        size: (u32, u32),
        at: flui_layer::TrackTime,
    ) {
        let popup = scene.popup();
        let view = popup.map(|&popup| (scene.version().popup_changed(popup.popup()), popup));
        let changed = std::mem::replace(&mut self.popup_shown, view) != view;
        if let Some(popup) = popup {
            self.include_popup(scene, popup.popup(), changed, at);
            return;
        }
        if changed {
            // The last frame showed a popup.
            self.damage.mark_full(flui_layer::FullReason::Unbounded);
        }
        self.include_tracks(scene, size, at);
        if self.can_be_partial() {
            self.include_backdrop_dependencies(scene, size, at);
        }
    }

    /// As [`Self::complete_damage`] for the page of `popup`: it is redrawn whole where the scene
    /// changed it, a track moved it or it is `another` page or another view of one. The damage
    /// sent with a version counts the window's surface alone, so a change of the page is not in it,
    /// and a region of it is no place on the page.
    fn include_popup(
        &mut self,
        scene: &flui_layer::Scene,
        popup: PopupId,
        another: bool,
        at: flui_layer::TrackTime,
    ) {
        let from = std::mem::replace(&mut self.tracks_at, at);
        if self.damage.owes_full() {
            return;
        }
        let moved = || scene.version().popup_moved(popup, from, at);
        if another || self.damage.region().is_some() || moved() {
            self.damage.mark_full(flui_layer::FullReason::Unbounded);
        }
    }

    /// Owes what the tracks of `scene` changed since the image the next frame
    /// draws over, now that they are drawn at `at` (ADR-0530 §3): no damage of
    /// the owner's holds it, since the owner sent no frame, or sent one that
    /// knows nothing of the time the last was drawn at. A layer the scene
    /// changed too is in the damage of its patch, wherever it stood.
    ///
    /// The time moves on with the damage owed, not with the frame shown: one
    /// that fails leaves its debt to the next.
    fn include_tracks(
        &mut self,
        scene: &flui_layer::Scene,
        size: (u32, u32),
        at: flui_layer::TrackTime,
    ) {
        use flui_layer::DamageRegion;

        let from = std::mem::replace(&mut self.tracks_at, at);
        if self.damage.owes_full() {
            return;
        }
        let moved = scene
            .version()
            .track_damage(from, at, size, &mut self.redraw);
        // A host whose damage is off sends that with every frame, and the
        // executor with every tick.
        match flui_layer::DamageMode::default().thresholded(moved, size) {
            DamageRegion::Region(region) => self.damage.mark_region(&region),
            DamageRegion::Unchanged => {}
            DamageRegion::Full(reason) => self.damage.mark_full(reason),
        }
    }

    /// Reconstruct every backdrop input before it reads the retained target.
    /// Retained pixels outside damage contain the previous frame's *final*
    /// composition, including later siblings, not the current ordered backdrop.
    ///
    /// The damage is closed as the frame redraws it, its tracks at `at`. A
    /// region of a version whose bounding box is predicted cheaper than its rects
    /// ([`region_cost`](crate::frame::region_cost)) becomes that box, which then
    /// closes as itself: a box redraws the gap between the rects, where a
    /// reader no rect met is cut by the box's scissor. Otherwise the closure
    /// of the region holds each read footprint it joined inside one rect,
    /// which that rect's pass redraws whole, and a reader no rect meets is
    /// left as the last frame drew it. A closure that adds a rect outside the
    /// box is planned and closed again, at most [`Region::MAX`] rounds before
    /// the frame repaints in full.
    ///
    /// [`Region::MAX`]: flui_layer::Region::MAX
    pub(super) fn include_backdrop_dependencies(
        &mut self,
        scene: &flui_layer::Scene,
        size: (u32, u32),
        at: flui_layer::TrackTime,
    ) {
        use flui_layer::{DamageRegion, Region};

        let version = scene.version();
        for _ in 0..Region::MAX {
            let Some(region) = self.damage.region() else {
                return;
            };
            let owed = DamageRegion::Region(region);
            // The version closes the damage over its own filters and
            // destination-reading chunks, reading only those (ADR-0304 §6):
            // each publication's damage was closed under its version, and the
            // damage owed here may join several.
            let closed = version.close_damage(owed, size, at, &mut self.redraw);
            self.apply_closed(owed, closed);
            let Some(region) = self.damage.region() else {
                return;
            };
            if region.rects().len() == 1 {
                return;
            }
            let predicted = || crate::frame::region_cost::shape(version, &region);
            #[cfg(any(test, feature = "testing"))]
            let shape = self.pinned_shape.unwrap_or_else(predicted);
            #[cfg(not(any(test, feature = "testing")))]
            let shape = predicted();
            if shape == RegionShape::Rects {
                return;
            }
            // Every rect overlaps the box, so the tracker folds them into it.
            self.damage.mark_rect(region.bounds());
        }
        // The closure kept growing past the rounds a region is closed in.
        self.damage.mark_full(flui_layer::FullReason::Unbounded);
    }

    /// Redraws every region in `shape` from now on, or in the shape predicted
    /// cheaper for `None`: what a bench times one shape by, and what a readback
    /// of either shape's pixels holds it with.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn pin_region_shape(&mut self, shape: Option<RegionShape>) {
        self.pinned_shape = shape;
    }

    /// The protocol whose every frame draws its fills by `route`.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn with_fills(mut self, route: crate::record::batches::FillRoute) -> Self {
        self.pinned_fills = Some(route);
        self
    }

    /// Marks what closing `region` added, rect by rect.
    fn apply_closed(&mut self, region: flui_layer::DamageRegion, closed: flui_layer::DamageRegion) {
        use flui_layer::DamageRegion;
        match closed {
            DamageRegion::Region(closed) if DamageRegion::Region(closed) != region => {
                self.damage.mark_region(&closed);
            }
            DamageRegion::Region(_) | DamageRegion::Unchanged => {}
            DamageRegion::Full(reason) => self.damage.mark_full(reason),
        }
    }

    /// Runs `plan` (not [`FramePlan::Skip`]) against `target`, timing the
    /// frame on the GPU under its epoch when `measure` lends a timestamp ring,
    /// and its steps on `measure`'s phase clock (ADR-0459).
    /// A pass that commits adds what it did to [`Self::counters`].
    ///
    /// - [`FramePlan::Direct`] renders into the surface; the retained target
    ///   does not see the frame and stops being valid.
    /// - A retained plan draws into its single retained image in place inside
    ///   the frame's one submission (ADR-0464 §1, §2). `valid` is cleared
    ///   immediately before submission and restored only once the frame's
    ///   error-scope verdict reports no fault (ADR-0460 §1): a pre-submission
    ///   failure writes nothing and leaves the previous image intact, while a
    ///   post-submission fault or unwind forces a full redraw on the next
    ///   frame.
    /// - Only a partial frame skips the full clear: each pass of its
    ///   region clears inside its own rect instead
    ///   (`damage::begin_partial`), keeping the retained pixels outside them.
    ///
    /// The frame takes its debt out of the tracker when its scope opens. Any
    /// end but a commit (an error, a GPU fault, an unwind) gives the debt back
    /// in full (ADR-0460 §3).
    ///
    /// Answers what the frame changed of the image the target showed after
    /// the last present ([`PresentDamage::of_frame`]), which a window slot
    /// hands its surface's present, and the committed frame's debt, which the
    /// caller pays once the frame is shown: an unwind before that drops it,
    /// and the next frame owes the whole target again. A skipped frame owed
    /// nothing, and its debt is empty.
    ///
    /// # Errors
    /// The content pass's failure; [`Error::Gpu`]
    /// when the device refused the frame's work, read after its last submit
    /// and before anything commits (ADR-0460 §1): the frame is not
    /// committed, and the retained image, where an object wgpu returned
    /// invalid may live, is dropped; one that is itself what is shown stays, and the next frame
    /// draws it whole (ADR-0554 §5).
    pub(crate) fn run(
        &mut self,
        plan: FramePlan,
        domain: &Arc<DeviceDomain>,
        target: FrameTarget<'_>,
        steps: &mut impl FrameSteps,
        measure: FrameMeasure<'_>,
    ) -> Result<(PresentDamage, OwedDamage<'_>)> {
        // Single-submission atomicity invariant (ADR-0464 §1, §2):
        // Every retained draw and its presentation blit are encoded into one
        // `FrameEncoder` and submitted in one `queue.submit`. Because wgpu
        // executes none of a submission's command buffers when any fails
        // validation, clearing `retained.valid` immediately before submission
        // and restoring it only after the error-scope verdict holds no fault
        // guarantees a half-written retained image is never presented again
        // before a full redraw replaces it. An image that is itself what is shown
        // may be seen as the fault left it until then (ADR-0554 §5). No other
        // submission may write a
        // window's image inside this frame path: the one the glyph pages make
        // of a page's copies runs ahead of the frame's (ADR-0511 §3).
        let mut owed = self.damage.take_owed();
        if matches!(plan, FramePlan::Skip) {
            return Ok((PresentDamage::FULL, owed));
        }
        let mut measure = measure;
        let mut scope = domain.begin_frame_scope()?;
        let mut error_scopes = (measure.error_scopes.is_some() && domain.uses_error_scopes())
            .then(|| crate::device::error_scopes::ErrorScopes::push(domain.device()));
        let cleanup = FrameCleanup(steps);
        // A partial frame weighs only what it redraws, and has to match the
        // pixels it leaves alone (ADR-0515 §2).
        let is_partial = matches!(plan, FramePlan::RetainedPartial(_));
        let followed = is_partial.then(|| self.retained.fills());
        #[cfg(any(test, feature = "testing"))]
        let followed = self.pinned_fills.or(followed);
        cleanup.0.painter().follow_fills(followed);
        let drawn = draw_frame(
            &mut self.retained,
            plan,
            domain,
            target,
            &mut *cleanup.0,
            &mut measure,
            (
                owed.cache_policy(),
                self.overlays,
                self.recorded_tint_phase,
                owed.had_scene_damage(),
            ),
        );
        // The verdict precedes the commit, whatever the work answered: the
        // first error in time names the cause.
        if let Some(captured) = scope.fault() {
            if let Ok((_, Some(timed))) = &drawn
                && let Some((ring, _)) = measure.timestamps.as_mut()
            {
                ring.fault_submitted(*timed);
            }
            drop(drawn);
            self.retained.fault();
            return Err(crate::error::Error::from(captured));
        }
        let ((mut recorded, wrote_retained, gpu, drawn_overlay, drew_recorded), _timed) = drawn?;
        if wrote_retained {
            self.retained.commit(cleanup.0.painter().fills_drawn());
        }
        if drew_recorded {
            self.recorded_tint_phase = self.recorded_tint_phase.wrapping_add(1);
        }
        let presented =
            PresentDamage::of_frame(&plan, &owed.old_overlay(), &drawn_overlay, target.size);
        owed.set_drawn_overlay(drawn_overlay);
        cleanup.0.committed();
        if let (Some(collector), Some(scopes)) = (measure.error_scopes.take(), error_scopes.take())
        {
            collector.collect(scopes);
        }
        recorded.gpu = gpu;
        tracing::trace!(
            nodes_entered = recorded.nodes_entered,
            cull_tests = recorded.cull_tests,
            chunks_recorded = recorded.chunks_recorded,
            region_passes = recorded.region_passes,
            recording_cache_hits = recorded.recording_cache_hits,
            render_passes = recorded.gpu.render_passes,
            pipeline_binds = recorded.gpu.pipeline_binds,
            bind_group_binds = recorded.gpu.bind_group_binds,
            draws = recorded.gpu.draws,
            texture_copies = recorded.gpu.texture_copies,
            clip_masks = recorded.gpu.clip_masks,
            multisample_passes = recorded.gpu.multisample_passes,
            sample_downgrades = recorded.gpu.sample_downgrades,
            texture_creations = recorded.gpu.texture_creations,
            bind_group_creations = recorded.gpu.bind_group_creations,
            uploaded_bytes = recorded.gpu.uploaded_bytes,
            copied_bytes = recorded.gpu.copied_bytes,
            resolved_bytes = recorded.gpu.resolved_bytes,
            "frame submitted"
        );
        *self.counters.get_or_insert_default() += recorded;
        drop(cleanup);
        let painter = steps.painter();
        self.owes_redraw = if painter.owes_entries(is_partial) {
            Some(RedrawOwed::Entries)
        } else {
            painter.owes_glyphs().then_some(RedrawOwed::Glyphs)
        };
        if self.owes_redraw.is_some() {
            owed.owe_next(RASTER_RESET);
        }
        Ok((presented, owed))
    }

    /// Opens a frame of the presentation: its counters start from none.
    /// Called once per frame, before its first pass, so the passes of one
    /// frame add up.
    pub(crate) fn begin_frame(&mut self) {
        self.counters = None;
    }

    /// What the committed passes of the frame [`Self::begin_frame`] opened
    /// did, summed; `None` when none committed (a skipped frame, one that
    /// failed).
    pub(crate) fn counters(&self) -> Option<RasterCounters> {
        self.counters
    }

    /// What the image drawn last lacks that the next frame may draw.
    pub(crate) const fn owes_redraw(&self) -> Option<RedrawOwed> {
        self.owes_redraw
    }

    /// The region a partial frame would redraw now: `None` when the frame
    /// repaints in full or owes nothing.
    #[cfg(test)]
    pub(crate) fn owed_region(&self) -> Option<flui_layer::Region> {
        self.damage.region()
    }

    /// Why the next frame repaints in full, when it does.
    #[cfg(test)]
    pub(crate) fn owed_full(&self) -> Option<flui_layer::FullReason> {
        self.damage.full_reason()
    }

    /// Pays what is owed, as a frame shown does.
    #[cfg(test)]
    pub(crate) fn settle_owed(&mut self) {
        self.damage.take_owed().paid();
    }

    /// Opens a frame that no damage producer accounted for (a scene
    /// lent to a window slot outside its frames, `RasterExecutor::render_immediate`):
    /// it renders in full. No report carries it: the painter's work it did is
    /// in the next committed report of the context
    /// ([`PainterReports`](crate::frame::painter_reports::PainterReports)).
    pub(crate) fn begin_unmanaged(&mut self) {
        self.damage.mark_full(RASTER_RESET);
    }

    /// Closes a frame opened by [`Self::begin_unmanaged`], whatever became of
    /// it. The frame showed a scene the producer never saw, so neither the
    /// retained target nor the producer's next diff describes the screen any
    /// more: the target is invalidated and the next frame renders in full,
    /// even one the producer found unchanged.
    pub(crate) fn end_unmanaged(&mut self) {
        self.retained.invalidate();
        self.damage.mark_full(RASTER_RESET);
    }

    /// Marks the next frame as requiring a full retained draw so a subsequent
    /// snapshot can copy the retained image (ADR-0472 §2).
    pub(crate) fn require_retained_image(&mut self) {
        self.damage.mark_full(RASTER_RESET);
    }

    /// Records the stamp of the frame whose pixels are held in the valid
    /// retained image (ADR-0472 §2).
    pub(crate) fn set_retained_frame(&mut self, frame: flui_foundation::FrameStamp) {
        self.retained.set_frame(frame);
    }

    /// The valid retained image and its last committed frame stamp, if any
    /// (ADR-0472 §2).
    pub(crate) fn snapshot_source(
        &self,
    ) -> Option<(
        &wgpu::Texture,
        wgpu::TextureFormat,
        (u32, u32),
        flui_foundation::FrameStamp,
    )> {
        self.retained.snapshot_source()
    }

    /// The retained target's texture, when one is allocated.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn retained_texture(&self) -> Option<&wgpu::Texture> {
        self.retained.texture()
    }

    /// Whether the retained target currently holds a valid committed frame.
    pub(crate) fn is_retained_valid(&self) -> bool {
        self.retained.is_valid()
    }
}

/// The full repaint owed once the raster side no longer holds what the screen
/// shows: a lent frame, a change of font namespace, something a frame left
/// out that its next one may draw.
const RASTER_RESET: flui_layer::FullReason =
    flui_layer::FullReason::Resync(flui_layer::ResyncReason::RasterReset);

/// What a frame's work answered: what it recorded, whether the frame wrote the
/// retained image in place (restored to valid only once the frame's verdict is
/// read), the GPU work it encoded, the overlay cover drawn onto the output
/// image, and whether any recorded-chunk tint was drawn.
type FrameWork = (
    RasterCounters,
    bool,
    crate::device::encoder::GpuWork,
    OverlayCover,
    bool,
);

/// [`FrameProtocol::run`]'s work, up to its last submit: the target it picks,
/// the content, the blit of a retained frame and the submission, its passes
/// stamped through the slot's timestamp ring when it has one, with debug
/// overlays encoded untallied and unstamped after them (ADR-0459 §4).
fn draw_frame(
    retained: &mut RetainedTarget,
    plan: FramePlan,
    domain: &Arc<DeviceDomain>,
    target: FrameTarget<'_>,
    steps: &mut impl FrameSteps,
    measure: &mut FrameMeasure<'_>,
    (reads, overlays, recorded_tint_phase, had_scene_damage): (
        crate::record::cache::CachePolicy,
        DebugOverlays,
        u8,
        bool,
    ),
) -> Result<(FrameWork, Option<crate::device::timestamps::TimedFrame>)> {
    use crate::device::phases::trace_span;

    let mut encoder = crate::device::encoder::FrameEncoder::new(
        domain.device(),
        Some("FLUI Complete Frame Encoder"),
    );
    // From the clear on, every pass of the frame carries its stamps.
    let timed = match measure.timestamps.as_mut() {
        Some((ring, epoch)) => ring.begin(&mut encoder, *epoch),
        None => None,
    };
    // An overlay-only frame (`!had_scene_damage`) recorded no content of the
    // scene's own: strip `RECORDED` so uncached chunks are not falsely tinted
    // as recorded this frame and `recorded_tint_phase` does not advance.
    let active_overlays = if had_scene_damage {
        overlays
    } else {
        overlays.difference(DebugOverlays::RECORDED)
    };
    if !active_overlays.is_empty() {
        steps
            .painter()
            .arm_overlay_marks(active_overlays, target.size);
    }
    let encoded = encode_frame(
        retained,
        plan,
        domain,
        target,
        steps,
        &mut *measure.clock,
        reads,
        &mut encoder,
    );
    let (recorded, wrote_retained, mut permits) = match encoded {
        Ok(encoded) => encoded,
        Err(error) => {
            if let (Some((ring, _)), Some(timed)) = (measure.timestamps.as_mut(), timed) {
                ring.abandon(timed);
            }
            return Err(error);
        }
    };
    let timed = match (measure.timestamps.as_mut(), timed) {
        (Some((ring, _)), Some(timed)) => ring.close_frame(&mut encoder, timed),
        _ => None,
    };
    let gpu = encoder.work();

    let output = target.output.filter(|_| !overlays.is_empty());
    let (drawn_overlay, drew_recorded) = if let Some(output) = output {
        let overlay_phase = trace_span(RasterStep::Overlay).entered();
        let overlay_started = web_time::Instant::now();
        let mut pass_overlays = active_overlays;
        if matches!(plan, FramePlan::RetainedOverlay)
            && pass_overlays.contains(DebugOverlays::LAYER_BOUNDS)
            && let Err(error) = steps.inspect_overlays()
        {
            tracing::warn!(
                target: "flui.gpu",
                event = "debug_overlay_dropped",
                %error,
                "debug overlay scene inspection failed; presenting the frame without layer bounds"
            );
            steps.painter().clear_overlay_marks();
            pass_overlays = pass_overlays.difference(DebugOverlays::LAYER_BOUNDS);
        }
        let overlay_damage = match &plan {
            FramePlan::RetainedPartial(region) => OverlayDamage::Region(region.rects()),
            FramePlan::Direct | FramePlan::RetainedFull if had_scene_damage => OverlayDamage::Whole,
            FramePlan::Direct
            | FramePlan::RetainedFull
            | FramePlan::RetainedOverlay
            | FramePlan::Skip => OverlayDamage::None,
        };
        let encoded_overlay = steps.overlay(
            pass_overlays,
            recorded_tint_phase,
            overlay_damage,
            (output, target.size),
            &mut encoder,
        );
        if let Some(permit) = encoded_overlay.permit {
            permits.push(permit);
        }
        measure.clock.since(RasterStep::Overlay, overlay_started);
        drop(overlay_phase);
        (encoded_overlay.cover, encoded_overlay.drew_recorded)
    } else {
        (OverlayCover::None, false)
    };

    let submit = trace_span(RasterStep::Submit).entered();
    let submit_started = web_time::Instant::now();
    if let (Some((ring, _)), Some(timed)) = (measure.timestamps.as_mut(), timed) {
        ring.resolve_and_copy(&mut encoder, timed);
    }
    // Clear `valid` right before submission so any fault, panic between submit
    // and verdict, or late async error leaves the retained image invalid until
    // a full frame redraws it (ADR-0464 §2).
    if wrote_retained {
        retained.invalidate();
    }
    let submitted = steps.submit(encoder, permits);
    measure.clock.since(RasterStep::Submit, submit_started);
    if let (Some((ring, _)), Some(timed)) = (measure.timestamps.as_mut(), timed) {
        // Commit the entry's state before closing the tracing span (user
        // subscriber code): a refused submission gives the entry back.
        match submitted {
            Ok(()) => ring.submitted(timed),
            Err(_) => ring.abandon(timed),
        }
    }
    drop(submit);
    submitted?;
    Ok((
        (recorded, wrote_retained, gpu, drawn_overlay, drew_recorded),
        timed,
    ))
}

/// [`draw_frame`]'s encoding: the target it picks, the content and the blit
/// of a retained frame, each timed on `clock`.
#[expect(
    clippy::too_many_arguments,
    reason = "the frame's borrows, split from `draw_frame` so the ring sees every exit"
)]
fn encode_frame(
    retained: &mut RetainedTarget,
    plan: FramePlan,
    domain: &Arc<DeviceDomain>,
    target: FrameTarget<'_>,
    steps: &mut impl FrameSteps,
    clock: &mut crate::device::phases::PhaseClock,
    reads: crate::record::cache::CachePolicy,
    encoder: &mut crate::device::encoder::FrameEncoder,
) -> Result<(
    RasterCounters,
    bool,
    crate::device::domain::SubmissionPermits,
)> {
    use crate::device::phases::trace_span;

    if matches!(plan, FramePlan::RetainedOverlay) {
        let retained_texture = retained.texture().ok_or(Error::MissingRetainedSource)?;
        let mut permits = crate::device::domain::SubmissionPermits::new();
        if let Some(output) = target.output {
            let _phase = trace_span(RasterStep::Blit).entered();
            let blit_started = web_time::Instant::now();
            permits.push(steps.blit(retained_texture, output.texture, output.view, encoder)?);
            clock.since(RasterStep::Blit, blit_started);
        }
        return Ok((RasterCounters::default(), false, permits));
    }

    let (wrote_retained, partial, retained_target) = match plan {
        // `FrameProtocol::run` answers a skipped frame before its work, and
        // `RetainedOverlay` returned above.
        FramePlan::Skip | FramePlan::RetainedOverlay => (false, None, None),
        FramePlan::Direct => {
            retained.invalidate();
            (false, None, None)
        }
        FramePlan::RetainedFull => (
            true,
            None,
            Some(retained.prepare(
                domain,
                target.size,
                target.format,
                false,
                encoder,
                steps.ledger(),
            )?),
        ),
        FramePlan::RetainedPartial(region) => (
            true,
            Some(region),
            Some(retained.prepare(
                domain,
                target.size,
                target.format,
                true,
                encoder,
                steps.ledger(),
            )?),
        ),
    };
    let (view, texture, retained_permit) = if let Some((view, texture, permit)) = retained_target {
        (view, texture, Some(permit))
    } else {
        let output = target.output.ok_or(Error::InvalidRenderTarget {
            reason: "a frame past the retained image needs an image to be shown by",
        })?;
        (output.view, output.texture, None)
    };
    let content_started = web_time::Instant::now();
    let recorded = steps.content(
        view,
        texture,
        wrote_retained,
        partial.as_ref(),
        reads,
        encoder,
    )?;
    steps.painter().content_phases_mut().settle_into(
        clock,
        content_started,
        content_started.elapsed(),
    );
    let mut permits = crate::device::domain::SubmissionPermits::new();
    if let Some(permit) = retained_permit {
        permits.push(permit);
        if let Some(output) = target.output {
            let _phase = trace_span(RasterStep::Blit).entered();
            let blit_started = web_time::Instant::now();
            permits.push(steps.blit(texture, output.texture, output.view, encoder)?);
            clock.since(RasterStep::Blit, blit_started);
        }
    }
    Ok((recorded, wrote_retained, permits))
}
