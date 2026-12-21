//! Damage accumulation for incremental rendering, and the plan a frame is
//! rendered by.
//!
//! [`crate::frame::damage::DamageTracker`] is a frame protocol's per-frame accumulator of dirty
//! area: the consuming half of ADR-0061 (the partial frame's scissor and the
//! self-heal of `FrameProtocol`). The producer is the retained scene: each
//! publication carries the footprint of its patches since the version on screen,
//! held to that base by `flui_layer::RasterBase` (ADR-0304 §5, §7), and reaches the tracker through
//! the raster executor's slot when the frame renders. A frame that is hidden or
//! stale never reaches the tracker: its slot owes the next frame a full repaint instead.
//!
//! The tracker is the one owner of the raster side's debt (ADR-0460 §3): the
//! plan reads it, a frame takes it out by move as an
//! [`OwedDamage`], and a frame that is not
//! shown gives it back in full.
//!
//! The accumulator keeps a [`Region`]: the rects of every publication owed,
//! up to [`Region::MAX`](flui_layer::Region::MAX) of them, a further one merging the cheapest pair as
//! the region itself does. [`crate::frame::damage::plan_frame`] turns it into where a frame renders;
//! a partial frame redraws its region in one pass per rect, each under its own scissor and culled
//! by its own rect. The frame protocol has already folded the rects into their bounding box when
//! `region_cost` predicted the box cheaper (ADR-0304 §9).
//!
//! wgpu does not expose a swapchain image's age, so the pixels outside a
//! scissor on a freshly acquired swapchain image are whatever an older frame
//! left there; a partial frame therefore renders into a
//! [`RetainedTarget`](crate::frame::retained_target::RetainedTarget) that holds the
//! last frame and blits the result to the swapchain.

use flui_foundation::geometry::Rect;
use flui_layer::{DamageRect, FullReason, Region, ResyncReason};

/// The full repaint a frame that was not shown gives back: the reason it
/// was drawing in full for, or a reset of what the raster side held.
const UNCOMMITTED: FullReason = FullReason::Resync(ResyncReason::RasterReset);

/// The rectangles a frame's debug overlays drew onto the presented image, owed
/// to the screen until a shown present covers them (ADR-0459 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OverlayCover {
    /// No overlay pixels sit on the presented image.
    #[default]
    None,
    /// Up to [`Region::MAX`] distinct overlay rectangles.
    Rects {
        rects: [Option<DamageRect>; Region::MAX],
        len: u8,
    },
    /// More than [`Region::MAX`] overlay rectangles, expanded to the whole
    /// surface.
    Full,
}

impl OverlayCover {
    /// Records `rect` among the overlay pixels drawn onto the target,
    /// expanding to [`Self::Full`] past [`Region::MAX`] distinct rectangles.
    pub(crate) fn push(&mut self, rect: DamageRect) {
        match self {
            Self::Full => {}
            Self::None => {
                let mut rects = [None; Region::MAX];
                rects[0] = Some(rect);
                *self = Self::Rects { rects, len: 1 };
            }
            Self::Rects { rects, len } => {
                let used = usize::from(*len);
                if rects[..used].contains(&Some(rect)) {
                    return;
                }
                if let Some(slot) = rects.get_mut(used) {
                    *slot = Some(rect);
                    *len += 1;
                } else {
                    *self = Self::Full;
                }
            }
        }
    }

    /// Folds `other`'s rectangles into `self`.
    pub(crate) fn merge(&mut self, other: Self) {
        match other {
            Self::None => {}
            Self::Full => *self = Self::Full,
            Self::Rects { rects, len } => {
                for rect in rects[..usize::from(len)].iter().flatten() {
                    self.push(*rect);
                }
            }
        }
    }

    /// Iterates the tracked rectangles when bounded; empty for [`Self::None`]
    /// and [`Self::Full`].
    pub(crate) fn rects(&self) -> impl Iterator<Item = DamageRect> + '_ {
        let (slice, len) = match self {
            Self::Rects { rects, len } => (rects.as_slice(), usize::from(*len)),
            Self::None | Self::Full => (&[][..], 0),
        };
        slice[..len].iter().copied().flatten()
    }
}

/// What a presentation's next frames must draw (ADR-0460 §3): the one owner
/// of the raster side's debt.
///
/// A fresh tracker owes a full repaint (nothing has been rendered yet).
/// Reading the plan does not change it; a frame takes the debt out by move
/// ([`DamageTracker::take_owed`]), and only a frame that is shown pays it.
#[derive(Debug, Clone)]
pub(crate) struct DamageTracker {
    region: Option<Region>,
    /// Why the whole frame repaints, when it does: wins over any rect.
    full: Option<FullReason>,
    /// Whether damage was switched off (`Full(DamageOff)`) since the last
    /// frame shown: the next frame records every chunk.
    damage_off: bool,
    /// Overlay pixels drawn onto the presented image by the last shown frame,
    /// which the retained target does not hold (ADR-0459 §4).
    overlay_on_screen: OverlayCover,
    /// Whether the slot's [`flui_foundation::DebugOverlays`] flags changed
    /// since the last shown frame.
    overlays_changed: bool,
}

impl DamageTracker {
    /// A tracker that owes a first frame in full.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            region: None,
            full: Some(FullReason::FirstFrame),
            damage_off: false,
            overlay_on_screen: OverlayCover::None,
            overlays_changed: false,
        }
    }

    /// Takes what the next frame draws out of the tracker, which owes
    /// nothing until a mark made while the frame runs. The frame carries the
    /// value to its end: [`OwedDamage::paid`] when it is shown; any other end
    /// (a fault, a refusal, an unwind) drops it, and its `Drop` gives it
    /// back as a full repaint, with the damage switched off if it was.
    pub(crate) fn take_owed(&mut self) -> OwedDamage<'_> {
        let had_scene_damage = self.has_scene_damage();
        // The region was read by the frame's plan; given back, the debt is
        // full and needs it no more.
        self.region = None;
        let owed = Owed {
            full: self.full.take(),
            damage_off: std::mem::take(&mut self.damage_off),
            had_scene_damage,
            old_overlay: std::mem::take(&mut self.overlay_on_screen),
            overlays_changed: std::mem::take(&mut self.overlays_changed),
            drawn_overlay: OverlayCover::None,
        };
        OwedDamage {
            tracker: self,
            owed: Some(owed),
        }
    }

    /// Notes that the slot's debug overlay flags changed, so an idle scene
    /// still owes one frame to draw or clear them (ADR-0459 §4).
    pub(crate) fn note_overlays_changed(&mut self) {
        self.overlays_changed = true;
    }

    /// Clears owed overlay screen rects when the surface itself is replaced or
    /// reconfigured (which already owes a full scene repaint).
    pub(crate) fn clear_overlay_cover(&mut self) {
        self.overlay_on_screen = OverlayCover::None;
    }

    /// Whether the slot's debug overlay flags changed since the last shown
    /// frame.
    #[must_use]
    pub(crate) const fn overlays_changed(&self) -> bool {
        self.overlays_changed
    }

    /// Damage was switched off: every frame up to the next one shown records
    /// every chunk, whatever it draws.
    pub(crate) fn switch_off(&mut self) {
        self.damage_off = true;
    }

    /// Adds every rect of `region` to the damaged area.
    pub(crate) fn mark_region(&mut self, region: &Region) {
        for &rect in region.rects() {
            self.mark_rect(rect);
        }
    }

    /// Adds `rect` to the damaged area.
    pub(crate) fn mark_rect(&mut self, rect: DamageRect) {
        match self.region.as_mut() {
            Some(region) => region.insert(rect),
            None => self.region = Some(Region::new(rect)),
        }
    }

    /// Adds the whole-pixel `rect` (clamped to `surface`) to the damaged area;
    /// an empty rect, or one off the surface, is a no-op.
    pub(crate) fn mark_pixel_rect(&mut self, rect: Rect<i32>, surface: (u32, u32)) {
        if rect.right() <= rect.left() || rect.bottom() <= rect.top() {
            return;
        }
        let rect_f64 = Rect::from_min_max(
            flui_foundation::geometry::Point::new(f64::from(rect.left()), f64::from(rect.top())),
            flui_foundation::geometry::Point::new(
                f64::from(rect.right()),
                f64::from(rect.bottom()),
            ),
        );
        if let Ok(Some(damage_rect)) = DamageRect::try_enclosing(rect_f64, surface) {
            self.mark_rect(damage_rect);
        }
    }

    /// Adds the whole pixels `rect` touches on a `surface` of
    /// `(width, height)`. An empty rect, or one off the surface, is a no-op;
    /// a rect that is not finite owes a full repaint.
    #[cfg(test)]
    pub(crate) fn mark_dirty(&mut self, rect: Rect<f64>, surface: (u32, u32)) {
        match DamageRect::try_enclosing(rect, surface) {
            Ok(Some(rect)) => self.mark_rect(rect),
            Ok(None) => {}
            Err(flui_layer::NonFiniteError) => self.mark_full(FullReason::NonFinite),
        }
    }

    /// Owes the whole frame for `reason`, unless a full repaint is owed
    /// already, whose reason stands; wins over any rect.
    pub(crate) fn mark_full(&mut self, reason: FullReason) {
        let _owed = self.full.get_or_insert(reason);
    }

    /// Why the whole frame must repaint, when it must. Production reads this
    /// through [`plan_frame`], which folds it into the plan.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn full_reason(&self) -> Option<FullReason> {
        self.full
    }

    /// The region a partial repaint redraws: `None` when the whole frame
    /// repaints (or nothing is dirty), else every marked rect.
    #[must_use]
    pub(crate) fn region(&self) -> Option<Region> {
        if self.full.is_some() {
            return None;
        }
        self.region
    }

    /// Whether the scene itself owes pixels.
    #[must_use]
    pub(crate) fn has_scene_damage(&self) -> bool {
        self.full.is_some() || self.region.is_some()
    }
}

/// The debt a frame took out of its [`DamageTracker`].
#[derive(Debug, Clone, Copy)]
struct Owed {
    full: Option<FullReason>,
    damage_off: bool,
    had_scene_damage: bool,
    old_overlay: OverlayCover,
    overlays_changed: bool,
    drawn_overlay: OverlayCover,
}

/// What one frame draws, taken out of its presentation's tracker by
/// [`DamageTracker::take_owed`] and carried to the frame's end.
///
/// A frame that is shown pays it ([`Self::paid`]). Dropped unpaid (a fault, a
/// refusal, an unwind), it gives the debt back to the tracker as a full
/// repaint for the frame's own full reason, or a reset of what the raster
/// side held, and with the damage still switched off if it was: the next
/// frame neither trusts a partial plan against pixels this one never
/// showed, nor replays recordings the switch-off asked it not to.
#[must_use = "a debt dropped unpaid is owed again in full"]
pub(crate) struct OwedDamage<'a> {
    tracker: &'a mut DamageTracker,
    /// `None` once paid.
    owed: Option<Owed>,
}

impl OwedDamage<'_> {
    /// Whether the frame may replay kept recordings: not when damage was
    /// switched off since the last frame shown.
    pub(crate) fn cache_policy(&self) -> crate::record::cache::CachePolicy {
        if self.owed.is_some_and(|owed| owed.damage_off) {
            crate::record::cache::CachePolicy::Bypass
        } else {
            crate::record::cache::CachePolicy::Enabled
        }
    }

    /// Whether this frame entered with scene damage of its own, rather than an
    /// overlay-only toggle on an idle window.
    pub(crate) fn had_scene_damage(&self) -> bool {
        self.owed.is_some_and(|owed| owed.had_scene_damage)
    }

    /// The overlay rectangles the last shown frame left on the surface.
    pub(crate) fn old_overlay(&self) -> OverlayCover {
        self.owed
            .map_or(OverlayCover::None, |owed| owed.old_overlay)
    }

    /// Records the overlay rectangles this frame drew onto the presented
    /// target, which become the next frame's owed overlay cover once shown.
    pub(crate) fn set_drawn_overlay(&mut self, drawn: OverlayCover) {
        if let Some(owed) = self.owed.as_mut() {
            owed.drawn_overlay = drawn;
        }
    }

    /// The frame was shown: the debt is paid. A mark made while the frame
    /// ran stays in the tracker, owed to the next frame, and any overlay
    /// rectangles this frame drew stay owed until a later shown frame covers
    /// them.
    pub(crate) fn paid(mut self) {
        if let Some(owed) = self.owed.take() {
            self.tracker.overlay_on_screen.merge(owed.drawn_overlay);
        }
    }
}

impl Drop for OwedDamage<'_> {
    fn drop(&mut self) {
        if let Some(owed) = self.owed.take() {
            if owed.had_scene_damage {
                self.tracker.mark_full(owed.full.unwrap_or(UNCOMMITTED));
            } else if owed.overlays_changed {
                self.tracker.overlays_changed = true;
            }
            self.tracker.damage_off |= owed.damage_off;
            self.tracker.overlay_on_screen.merge(owed.old_overlay);
        }
    }
}

/// Where and how much of a frame is rendered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FramePlan {
    /// Nothing is owed: no damage since the last presented frame.
    Skip,
    /// Everything, straight into the swapchain image. The retained target
    /// does not see this frame, so it stops being valid.
    Direct,
    /// Everything, into the retained target, then a blit to the swapchain.
    /// Taken when the frame needs an intermediate anyway (a surface without
    /// `COPY_SRC`), where it costs nothing extra, and to warm the target up
    /// for a partial frame that found it invalid.
    RetainedFull,
    /// Only the region, into a valid retained target, then a blit of the
    /// whole target to the swapchain (ADR-0304 §9).
    ///
    /// The region is redrawn rect by rect, at most [`Region::MAX`] passes:
    /// each pass clears its rect to the background and redraws, under that
    /// rect's scissor, everything a walk culled by that rect reaches. No
    /// pixel outside the rects is written, and every chunk that meets a
    /// written pixel is drawn there once, in paint order. The region is the
    /// damage the frame closed over its backdrop readers, already folded into
    /// its bounding box where that was predicted cheaper
    /// (`FrameProtocol::include_backdrop_dependencies`, ADR-0304 §9).
    RetainedPartial(Region),
    /// The scene itself is unchanged and the retained target is valid, while
    /// the slot's debug overlays changed (ADR-0459 §4): blit the clean
    /// retained target to the surface and draw or clear the overlays over it.
    RetainedOverlay,
}

/// The plan for the next frame, from the damage owed, whether the retained
/// target holds the last presented frame, and whether the surface needs an
/// intermediate target at all.
///
/// A partial frame is never rendered straight into the swapchain: without a
/// buffer age, the pixels outside its scissor would come from an arbitrary
/// older frame.
pub(crate) fn plan_frame(
    tracker: &DamageTracker,
    retained_valid: bool,
    intermediate_required: bool,
) -> FramePlan {
    if !tracker.has_scene_damage() {
        if !tracker.overlays_changed() {
            return FramePlan::Skip;
        }
        return if retained_valid {
            FramePlan::RetainedOverlay
        } else if intermediate_required {
            FramePlan::RetainedFull
        } else {
            FramePlan::Direct
        };
    }
    match tracker.region() {
        Some(region) if retained_valid => FramePlan::RetainedPartial(region),
        Some(_) => FramePlan::RetainedFull,
        None if intermediate_required => FramePlan::RetainedFull,
        None => FramePlan::Direct,
    }
}

/// Opens one pass of a partial frame on `painter`: scissors every later draw
/// to `rect`, and writes `clear`, the colour the frame's full clear writes,
/// over it. Returns the pixels the pass redraws, which a walk of it must not
/// skip.
///
/// The clear has to be a draw inside the scissor rather than the full-frame
/// clear pass, which would wipe the retained pixels outside the damage; and
/// it has to come first, because the content inside the damage blends over
/// the background, not over what the previous frame left there. It is a draw
/// in a pipeline of its own with blending off
/// ([`FramePainter::clear_background`](crate::painter::FramePainter::clear_background)),
/// not a fill: a fill blends, so a transparent background would leave the
/// retained pixels under it, and `BlendMode::Src` takes the coverage blend
/// that needs dual-source blending (ADR-0469 §2).
#[must_use = "a walk of the frame culls by the pixels it redraws"]
pub(crate) fn begin_partial(
    painter: &mut crate::painter::FramePainter,
    rect: DamageRect,
    clear: crate::frame::clear::ClearColor,
) -> Rect<f64> {
    let redrawn = rect.to_rect();
    painter.clip_rect_enclosing(redrawn);
    painter.begin_partial_rect(rect, clear);
    redrawn
}

#[cfg(test)]
mod tests {
    use super::*;

    const SURFACE: (u32, u32) = (200, 200);

    fn rect(l: f64, t: f64, r: f64, b: f64) -> DamageRect {
        DamageRect::try_enclosing(Rect::from_ltrb(l, t, r, b), SURFACE)
            .expect("finite")
            .expect("on the surface")
    }

    fn region(rects: &[DamageRect]) -> Region {
        let (first, rest) = rects.split_first().expect("a region has a rect");
        let mut region = Region::new(*first);
        for &rect in rest {
            region.insert(rect);
        }
        region
    }

    /// A tracker whose first frame committed: it owes nothing.
    fn clean() -> DamageTracker {
        let mut tracker = DamageTracker::new();
        tracker.take_owed().paid();
        tracker
    }

    fn tracker_of(rects: &[DamageRect]) -> DamageTracker {
        let mut tracker = clean();
        tracker.mark_region(&region(rects));
        tracker
    }

    /// The plan from the damage owed and the retained target: a partial
    /// frame redraws its region rect by rect, a region of distant rects as
    /// those rects and not as their bounding box.
    #[test]
    fn plan_frame_table() {
        let clean = clean();
        let full = DamageTracker::new();
        let dirty = {
            let mut tracker = clean.clone();
            tracker.mark_dirty(Rect::from_ltrb(10.0, 10.0, 20.0, 20.0), SURFACE);
            tracker
        };
        let partial = |rects: &[DamageRect]| FramePlan::RetainedPartial(region(rects));
        let dirty_rect = partial(&[rect(10.0, 10.0, 20.0, 20.0)]);
        let one = rect(10.0, 10.0, 30.0, 30.0);
        let far = rect(170.0, 170.0, 190.0, 190.0);
        // Beside `one` with a 2-pixel gap.
        let adjacent = rect(32.0, 10.0, 52.0, 30.0);

        // (case, tracker, retained valid, intermediate required) -> plan
        let cases = [
            ("clean", &clean, false, false, FramePlan::Skip),
            ("clean, valid", &clean, true, true, FramePlan::Skip),
            ("full", &full, false, false, FramePlan::Direct),
            ("full, valid", &full, true, false, FramePlan::Direct),
            (
                "full, intermediate",
                &full,
                false,
                true,
                FramePlan::RetainedFull,
            ),
            ("full, both", &full, true, true, FramePlan::RetainedFull),
            (
                "dirty, invalid",
                &dirty,
                false,
                false,
                FramePlan::RetainedFull,
            ),
            (
                "dirty, invalid, intermediate",
                &dirty,
                false,
                true,
                FramePlan::RetainedFull,
            ),
            ("dirty", &dirty, true, false, dirty_rect),
            ("dirty, intermediate", &dirty, true, true, dirty_rect),
            (
                "one rect",
                &tracker_of(&[one]),
                true,
                false,
                partial(&[one]),
            ),
            (
                "two distant rects",
                &tracker_of(&[one, far]),
                true,
                false,
                partial(&[one, far]),
            ),
            (
                "two adjacent rects",
                &tracker_of(&[one, adjacent]),
                true,
                false,
                partial(&[one, adjacent]),
            ),
            (
                "two distant rects, invalid",
                &tracker_of(&[one, far]),
                false,
                false,
                FramePlan::RetainedFull,
            ),
        ];
        for (case, tracker, valid, intermediate, expected) in cases {
            assert_eq!(
                plan_frame(tracker, valid, intermediate),
                expected,
                "{case}: full={:?} region={:?} valid={valid} intermediate={intermediate}",
                tracker.full_reason(),
                tracker.region(),
            );
        }
    }

    /// The tracker keeps each rect apart, merging overlapping ones as the
    /// region does, and a rect that is not finite owes a full repaint.
    #[test]
    fn the_tracker_keeps_the_rects_apart() {
        let mut tracker = clean();
        tracker.mark_dirty(Rect::from_ltrb(10.0, 10.0, 30.0, 30.0), SURFACE);
        tracker.mark_region(&region(&[rect(170.0, 170.0, 190.0, 190.0)]));
        tracker.mark_dirty(Rect::from_ltrb(20.5, 20.5, 40.0, 40.0), SURFACE);
        let held = tracker.region().expect("partial damage");
        assert_eq!(
            held.rects(),
            &[
                rect(170.0, 170.0, 190.0, 190.0),
                rect(10.0, 10.0, 40.0, 40.0)
            ],
            "the overlapping rects merged into their box, the distant one stayed apart"
        );
        tracker.mark_dirty(Rect::from_ltrb(300.0, 300.0, 310.0, 310.0), SURFACE);
        assert_eq!(tracker.region(), Some(held), "a rect off the surface");
        tracker.mark_dirty(Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 10.0), SURFACE);
        assert_eq!(
            tracker.full_reason(),
            Some(FullReason::NonFinite),
            "a rect that is not finite"
        );
        assert_eq!(tracker.region(), None);
    }

    /// Reading the plan changes nothing; a frame that commits pays its debt,
    /// and a full repaint marked while it ran is owed to the next frame.
    #[test]
    fn a_mark_made_while_a_frame_runs_is_owed_to_the_next_frame() {
        let mut tracker = tracker_of(&[rect(10.0, 10.0, 20.0, 20.0)]);
        let first = plan_frame(&tracker, true, false);
        assert_eq!(plan_frame(&tracker, true, false), first, "a plan is a read");
        let owed = tracker.take_owed();
        owed.tracker.mark_full(FullReason::SurfaceChanged);
        owed.paid();
        assert_eq!(tracker.full_reason(), Some(FullReason::SurfaceChanged));
        assert_eq!(plan_frame(&tracker, true, false), FramePlan::Direct);
        tracker.take_owed().paid();
        assert_eq!(plan_frame(&tracker, true, false), FramePlan::Skip);
    }

    /// A frame that ends without committing (a fault, a refusal, an unwind)
    /// gives its debt back as a full repaint for its own reason, or a reset.
    #[test]
    fn an_uncommitted_frame_gives_its_debt_back_in_full() {
        let mut tracker = tracker_of(&[rect(10.0, 10.0, 20.0, 20.0)]);
        drop(tracker.take_owed());
        assert_eq!(tracker.full_reason(), Some(UNCOMMITTED));

        let mut tracker = clean();
        tracker.mark_full(FullReason::BackgroundChanged);
        drop(tracker.take_owed());
        assert_eq!(tracker.full_reason(), Some(FullReason::BackgroundChanged));

        let mut tracker = clean();
        tracker.mark_rect(rect(10.0, 10.0, 20.0, 20.0));
        let mut unwound = flui_foundation::panic::FirstPanic::new();
        let returned = unwound.contain(|| {
            let _owed = tracker.take_owed();
            panic!("the frame unwinds");
        });
        assert!(returned.is_none(), "the frame unwound");
        flui_foundation::panic::discard_payload(
            unwound
                .into_payload()
                .expect("the contained frame holds its panic"),
        );
        assert_eq!(tracker.full_reason(), Some(UNCOMMITTED));
    }

    /// A frame that switched damage off and did not commit gives the switch
    /// back with its debt, so the next frame still records every chunk.
    #[test]
    fn a_faulted_damage_off_frame_gives_damage_off_back() {
        use crate::record::cache::CachePolicy;

        let mut tracker = clean();
        tracker.switch_off();
        tracker.mark_full(FullReason::DamageOff);
        let owed = tracker.take_owed();
        assert_eq!(owed.cache_policy(), CachePolicy::Bypass);
        drop(owed);
        assert_eq!(
            tracker.take_owed().cache_policy(),
            CachePolicy::Bypass,
            "the switch-off is owed again"
        );
        assert_eq!(
            tracker.take_owed().cache_policy(),
            CachePolicy::Bypass,
            "and once more, since the frame before did not commit"
        );
        tracker.take_owed().paid();
        assert_eq!(tracker.take_owed().cache_policy(), CachePolicy::Enabled);
    }
}
