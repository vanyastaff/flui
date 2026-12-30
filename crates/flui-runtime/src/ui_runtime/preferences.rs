use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use flui_foundation::{
    MonotonicClock, PresentationId, geometry::DevicePixelRatio, panic::FirstPanic,
};
use flui_interaction::gesture::GestureProfiles;
use flui_platform::{
    DisplayId, GestureGeometry, GesturePreferences, PreferenceQueryError, SystemPreferences,
};

use super::UiRuntime;
use crate::{
    owner::SystemPreferencesSnapshot,
    presentation::{PresentationState, emulated::EmulatedPreferences},
};

#[cfg(test)]
pub(crate) mod tests;

type RetryBudget = Rc<RefCell<Option<Vec<PresentationId>>>>;

/// An owner operation and its nested gates/pumps share one retry budget. The
/// owned guard leaves no borrow on the runtime while the host drives a frame.
pub(crate) enum GeometryTurn {
    Owner(RetryBudget),
    Joined(RetryBudget),
}

impl GeometryTurn {
    fn admit(&self, id: PresentationId) -> bool {
        let (Self::Owner(budget) | Self::Joined(budget)) = self;
        let mut turn = budget.borrow_mut();
        let attempts = turn
            .as_mut()
            .expect("BUG: geometry turn guard outlived its owner");
        if attempts.contains(&id) {
            return false;
        }
        attempts.push(id);
        true
    }
}

impl Drop for GeometryTurn {
    fn drop(&mut self) {
        if let Self::Owner(budget) = self {
            // Only framework IDs retire here, with no user code or runtime borrow.
            budget.borrow_mut().take();
        }
    }
}

/// One presentation's gesture geometry, held for the display it was read on
/// and in that display's pixel context (ADR-0212 §2).
#[derive(Debug)]
pub(crate) struct GeometryProjection {
    context: DevicePixelRatio,
    /// The display the presentation is on; `None` when its window cannot say.
    display: Option<DisplayId>,
    accepted: Option<GestureGeometry>,
    /// The display `accepted` was read on.
    accepted_display: Option<DisplayId>,
    barrier: Rc<()>,
    pending: Option<QueryDebt>,
}

impl Default for GeometryProjection {
    fn default() -> Self {
        Self {
            context: DevicePixelRatio::ONE,
            display: None,
            accepted: None,
            accepted_display: None,
            barrier: Rc::new(()),
            pending: None,
        }
    }
}

#[derive(Clone, Debug)]
struct QueryDebt {
    barrier: Rc<()>,
    deadline: web_time::Instant,
    delay: Duration,
}

impl GeometryProjection {
    pub(crate) fn next_wake(&self) -> Option<web_time::Instant> {
        self.pending.as_ref().map(|debt| debt.deadline)
    }

    /// Geometry read on another display or at another scale is not this
    /// context's, even while its replacement query is pending.
    fn geometry(&self) -> Option<GestureGeometry> {
        self.accepted.filter(|geometry| {
            geometry.pixel_ratio() == self.context && self.accepted_display == self.display
        })
    }

    /// Acknowledgement and projection acceptance are separate: a successful
    /// exact query settles delivery even when its deterministic projection fails.
    fn accept(
        &mut self,
        baseline: &GestureProfiles,
        preferences: &GesturePreferences,
        query: Result<Option<GestureGeometry>, PreferenceQueryError>,
    ) -> Option<String> {
        match query {
            Ok(geometry)
                if geometry.is_none_or(|geometry| geometry.pixel_ratio() == self.context) =>
            {
                self.pending = None;
                match baseline.resolve_preferences(preferences, geometry.as_ref()) {
                    Ok(_) => {
                        self.accepted = geometry;
                        self.accepted_display = self.display;
                        None
                    }
                    Err(error) => Some(error.to_string()),
                }
            }
            Ok(_) => Some("native gesture geometry belongs to another pixel ratio".to_owned()),
            Err(error) => Some(error.to_string()),
        }
    }
}

/// The scale `presentation`'s content is laid out for.
pub(super) fn pixel_context(presentation: &PresentationState) -> DevicePixelRatio {
    presentation
        .renderer()
        .root_pipeline_owner()
        .with(flui_rendering::PipelineOwner::device_pixel_ratio)
}

/// The display the presentation's window is on, when its backend can say.
fn current_display(presentation: &PresentationState) -> Option<DisplayId> {
    presentation
        .with_window(|window| window.state().display)
        .flatten()
}

/// What the root of a window takes over from a publication, to be told of once every borrow is
/// released: the wake of its pipeline and the rebuild of its root.
#[must_use = "notify the root once every borrow of the presentation is released"]
pub(super) struct RootChange {
    visual_update: Option<flui_rendering::pipeline::DeferredVisualUpdate>,
    rebuild: Option<flui_view::RebuildHandle>,
}

impl RootChange {
    /// Delivers both, the root's rebuild although the pipeline's wake, the host's code, panics.
    pub(super) fn notify_with(self, scope: &mut flui_foundation::panic::RecoveryScope<'_>) {
        let Self {
            visual_update,
            rebuild,
        } = self;
        if let Some(visual_update) = visual_update {
            visual_update.notify_with(scope);
        }
        if let Some(handle) = rebuild.as_ref() {
            scope.run(|| handle.schedule(flui_view::RebuildReason::StateChange));
        }
        scope.retire(rebuild);
    }

    /// [`Self::notify_with`] in a boundary of its own, which raises the first failure.
    pub(super) fn notify(self) {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        recovery.run_with(|scope| self.notify_with(scope));
        recovery.finish();
    }
}

/// How `presentation` sizes its text: by the scale emulated in it, else by the source its host
/// installed, which reads its user's setting size by size, else by the scale its host reports.
///
/// The source keeps its service and its answers while a scale is emulated, and sizes the text
/// again when none is.
pub(super) fn effective_sizing(
    presentation: &PresentationState,
    host: Option<&SystemPreferences>,
) -> flui_painting::TextSizing {
    let emulated = presentation.emulation.get().text_scale;
    if emulated.is_none()
        && let Some(installed) = presentation.text_preparation.borrow().installed_policy()
    {
        return installed;
    }
    let scale = emulated.or_else(|| host.and_then(SystemPreferences::text_scale));
    flui_painting::TextSizing::linear(scale.unwrap_or(1.0))
        .expect("BUG: a text scale is checked where it is accepted")
}

/// The user's motion preference in `presentation`: the one emulated in it, else the host's.
fn system_motion(
    presentation: &PresentationState,
    host: &SystemPreferences,
) -> flui_platform::MotionPreference {
    (presentation.emulation.get().motion)
        .or_else(|| host.motion())
        .unwrap_or(flui_platform::MotionPreference::NoPreference)
}

/// Commits what `presentation`'s root holds of the preferences: `host`'s under what is emulated.
fn commit_root(presentation: &PresentationState, host: &SystemPreferences) -> RootChange {
    let sizing = effective_sizing(presentation, Some(host));
    let high_contrast = (presentation.emulation.get().high_contrast).or(host.high_contrast());
    let visual_update = presentation
        .renderer()
        .root_pipeline_owner()
        .with_mut(|owner| owner.set_text_sizing(sizing.clone()));
    let rebuild = presentation.media_query.commit(|data| {
        data.text_sizing = sizing;
        data.font_weight_adjustment = match host.text_weight() {
            Some(flui_platform::TextWeightPreference::Bold) => 300,
            Some(flui_platform::TextWeightPreference::Adjustment(value)) => value.get(),
            _ => 0,
        };
        data.high_contrast = high_contrast.unwrap_or(false);
        data.motion = presentation.motion_policy();
        data.preferred_locales = host.locales().map(Into::into);
        data.regional_formats = host.regional().clone();
        // Both are finite sRGB with straight alpha in 0..=1, each
        // checked where the host built it.
        data.accent_color = host
            .accent_color()
            .map(|color| flui_painting::styling::Color::from_rgba_f32_array(color.to_array()));
        data.scroll_bars = *host.scroll_bars();
    });
    RootChange {
        visual_update,
        rebuild,
    }
}

pub(super) fn publish(
    presentation: &PresentationState,
    values: &SystemPreferences,
    now: web_time::Instant,
) {
    presentation
        .haptics()
        .set_preference(values.haptics() != Some(false));
    presentation.set_system_motion(system_motion(presentation, values));
    refresh(presentation, values, now, true);
}

fn refresh(
    presentation: &PresentationState,
    values: &SystemPreferences,
    now: web_time::Instant,
    barrier: bool,
) {
    if presentation.closing_requested.get() {
        return;
    }
    let context = pixel_context(presentation);
    let display = barrier.then(|| current_display(presentation)).flatten();
    let attempt = {
        let mut state = presentation.gesture_geometry.borrow_mut();
        if barrier {
            // The in-flight attempt keeps the previous identity alive, so a
            // replacement cannot alias it even if allocator addresses recycle.
            let identity = Rc::new(());
            state.context = context;
            state.display = display;
            state.barrier = Rc::clone(&identity);
            let debt = QueryDebt {
                barrier: identity,
                deadline: now + Duration::from_millis(100),
                delay: Duration::from_millis(100),
            };
            state.pending = Some(debt.clone());
            debt
        } else {
            let Some(mut debt) = state
                .pending
                .as_ref()
                .filter(|debt| debt.deadline <= now)
                .cloned()
            else {
                return;
            };
            debt.delay = (debt.delay * 2).min(Duration::from_secs(1));
            debt.deadline = now + debt.delay;
            state.pending = Some(debt.clone());
            debt
        }
    };
    // Commit retry debt before native/user code; never lend the projection cell
    // or the preference snapshot's RefCell through this boundary.
    let mut recovery = flui_foundation::panic::PanicRecovery::new();
    let mut query = None;
    recovery.run(|| {
        query = Some(presentation.with_window(|window| window.gesture_geometry()));
    });
    let mut diagnostic = None;
    let geometry = {
        let mut state = presentation.gesture_geometry.borrow_mut();
        if !Rc::ptr_eq(&state.barrier, &attempt.barrier) || presentation.closing_requested.get() {
            drop(state);
            recovery.finish();
            return;
        }
        match query {
            Some(Some(answer)) => {
                diagnostic = state.accept(
                    &presentation.gestures().default_profiles(),
                    values.gestures(),
                    answer,
                );
            }
            // The window is gone, and a presentation is never given another: no retry could be
            // answered, and one would wake the owner for nothing until the presentation closes.
            Some(None) => state.pending = None,
            // The query panicked: its retry stands.
            None => {}
        }
        state.geometry()
    };
    let settings = presentation
        .gestures()
        .default_profiles()
        .resolve_preferences(values.gestures(), geometry.as_ref())
        .expect("BUG: retained gesture geometry was previously projected successfully");
    presentation.gesture_settings.replace(settings);
    presentation
        .wheel_preferences
        .replace(values.wheel().clone());
    if let Some(diagnostic) = diagnostic {
        recovery.run(
            || tracing::warn!(%diagnostic, "gesture preference projection retained its fallback"),
        );
    }
    let current = Rc::ptr_eq(
        &presentation.gesture_geometry.borrow().barrier,
        &attempt.barrier,
    ) && !presentation.closing_requested.get();
    if barrier && current {
        recovery.run_with(|scope| {
            commit_root(presentation, values).notify_with(scope);
        });
    }
    // A slow failed getter/diagnostic must not return an already overdue retry.
    // This pacing is separate from the structural per-operation turn budget.
    recovery.run(|| {
        let completed = MonotonicClock::now(presentation.clock().source());
        let mut state = presentation.gesture_geometry.borrow_mut();
        if let Some(debt) = state
            .pending
            .as_mut()
            .filter(|debt| Rc::ptr_eq(&debt.barrier, &attempt.barrier))
        {
            debt.deadline = debt.deadline.max(completed + debt.delay);
        }
    });
    recovery.finish();
}

impl UiRuntime {
    /// Set the factory that renders a recovered build, mount or update failure
    /// in every current and later presentation of this runtime, or `None` for
    /// the default [`ErrorView`](flui_view::ErrorView). It applies from the
    /// next recovery on; failures already substituted keep their view.
    pub fn set_error_view_builder(&self, builder: Option<flui_view::ErrorViewBuilder>) {
        self.error_view_builder.set(builder);
        for presentation in self.presentations.iter() {
            presentation.set_error_view_builder(builder);
        }
    }

    /// Apply an application override to every current and later presentation.
    /// Clocks commit before any inherited-data notification or platform wake.
    pub fn set_motion_override(&self, preference: flui_animation::MotionOverride) {
        if self.motion_override.replace(preference) == preference {
            return;
        }
        for presentation in self.presentations.iter() {
            presentation.set_motion_override(preference);
            presentation.mark_redraw_pending();
        }
        let mut first_failure = FirstPanic::new();
        for presentation in self.presentations.iter() {
            // A presentation's motion policy runs contained so the others are refreshed.
            first_failure.contain(|| {
                let policy = presentation.motion_policy();
                presentation.media_query.update(|data| data.motion = policy);
            });
            // A redraw request runs contained so other presentations are refreshed.
            first_failure.contain(|| self.request_redraw_for(presentation));
        }
        first_failure.resume();
    }

    /// Sets `emulated` as `presentation`'s preferences in its host's place, in place of what was
    /// set, and commits what its clock and its root make of it over the host's latest report. The
    /// caller tells the root ([`RootChange::notify`]) and asks for the frame that shows it.
    ///
    /// This is no report of the host: it takes no revision and reads nothing of the window again.
    pub(super) fn emulate(
        &self,
        presentation: &PresentationState,
        emulated: EmulatedPreferences,
    ) -> RootChange {
        presentation.emulation.set(emulated);
        let host =
            (self.preferences.borrow().as_ref()).map(|snapshot| Arc::clone(&snapshot.values));
        let unknown = SystemPreferences::default();
        let host = host.as_deref().unwrap_or(&unknown);
        presentation.set_system_motion(system_motion(presentation, host));
        let brightness = presentation.emulation.brightness();
        let shown = (presentation.media_query).commit(|data| data.platform_brightness = brightness);
        let mut change = commit_root(presentation, host);
        change.rebuild = change.rebuild.or(shown);
        change
    }

    pub(crate) fn begin_geometry_turn(&self) -> GeometryTurn {
        let mut turn = self.geometry_turn.borrow_mut();
        if turn.is_some() {
            GeometryTurn::Joined(Rc::clone(&self.geometry_turn))
        } else {
            *turn = Some(Vec::new());
            GeometryTurn::Owner(Rc::clone(&self.geometry_turn))
        }
    }

    /// Presentation `id`'s window moved and may be on another display: gesture
    /// geometry is re-read for new contacts when the display changed (ADR-0212 §2),
    /// and the window is handed its last committed input regions again, so its
    /// backend re-sends them when the display differs (ADR-0217 §5).
    ///
    /// Each step runs even when the other panics; the first panic resumes
    /// afterwards.
    pub(crate) fn window_moved(&self, id: flui_foundation::PresentationId) {
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.refresh_gesture_context_for(id));
        first.contain(|| {
            if let Some(presentation) = self.presentations.get(id) {
                presentation.republish_input_regions();
            }
        });
        first.resume();
    }

    /// Replace presentation `id`'s per-kind gesture presets, as a replay
    /// restores the ones a recording was made under, and resolve the
    /// preferences in effect over them for its new contacts.
    #[cfg(feature = "testing")]
    pub fn replace_gesture_profiles(
        &self,
        id: flui_foundation::PresentationId,
        profiles: GestureProfiles,
    ) {
        let Some(presentation) = self.presentations.get(id) else {
            return;
        };
        presentation.gestures().replace_default_profiles(profiles);
        let values = self
            .preferences
            .borrow()
            .as_ref()
            .map(|snapshot| std::sync::Arc::clone(&snapshot.values));
        let unknown = SystemPreferences::default();
        refresh(
            presentation,
            values.as_deref().unwrap_or(&unknown),
            self.clock.now(),
            true,
        );
    }

    /// Re-read presentation `id`'s gesture geometry when its display or that
    /// display's scale changed. Active contacts keep their admitted settings.
    pub(crate) fn refresh_gesture_context_for(&self, id: flui_foundation::PresentationId) {
        let Some(presentation) = self.presentations.get(id) else {
            return;
        };
        let context = pixel_context(presentation);
        let display = current_display(presentation);
        {
            let state = presentation.gesture_geometry.borrow();
            if state.context == context && state.display == display {
                return;
            }
        }
        let values = self
            .preferences
            .borrow()
            .as_ref()
            .map(|snapshot| std::sync::Arc::clone(&snapshot.values));
        let unknown = SystemPreferences::default();
        refresh(
            presentation,
            values.as_deref().unwrap_or(&unknown),
            self.clock.now(),
            true,
        );
    }

    /// Re-read presentation `id`'s native gesture geometry through the barrier a
    /// pixel-ratio change uses, whether or not the ratio changed: the display
    /// the window is on is part of what the geometry is measured against.
    pub(crate) fn reread_gesture_geometry_for(&self, id: flui_foundation::PresentationId) {
        let Some(presentation) = self.presentations.get(id) else {
            return;
        };
        let values = self
            .preferences
            .borrow()
            .as_ref()
            .map(|snapshot| std::sync::Arc::clone(&snapshot.values));
        let unknown = SystemPreferences::default();
        refresh(
            presentation,
            values.as_deref().unwrap_or(&unknown),
            self.clock.now(),
            true,
        );
    }

    pub(super) fn service_gesture_geometry(&self, turn: &GeometryTurn) {
        let values = self
            .preferences
            .borrow()
            .as_ref()
            .map(|snapshot| std::sync::Arc::clone(&snapshot.values));
        let unknown = SystemPreferences::default();
        let now = self.clock.now();
        let mut first_failure = FirstPanic::new();
        for presentation in self.presentations.iter() {
            let due = !presentation.closing_requested.get()
                && presentation
                    .gesture_geometry
                    .borrow()
                    .next_wake()
                    .is_some_and(|deadline| deadline <= now);
            if !due || !turn.admit(presentation.id()) {
                continue;
            }
            // A presentation's refresh runs contained so the others are refreshed.
            first_failure.contain(|| {
                refresh(
                    presentation,
                    values.as_deref().unwrap_or(&unknown),
                    now,
                    false,
                );
            });
        }
        first_failure.resume();
    }

    pub(crate) fn preferences_belong_to(&self, origin: &Rc<()>) -> bool {
        self.preferences
            .borrow()
            .as_ref()
            .is_none_or(|current| Rc::ptr_eq(&current.origin, origin))
    }

    pub(crate) fn apply_preferences(&self, snapshot: SystemPreferencesSnapshot) {
        let motion_changed;
        let saver_changed;
        let smoothing_changed;
        {
            let current = self.preferences.borrow();
            let before = current.as_ref().map(|current| &current.values);
            motion_changed = before.and_then(|values| values.motion()) != snapshot.values.motion();
            saver_changed =
                before.and_then(|values| values.energy_saver()) != snapshot.values.energy_saver();
            smoothing_changed = before.and_then(|values| values.text_smoothing())
                != snapshot.values.text_smoothing();
            if let Some(current) = current.as_ref() {
                assert!(
                    Rc::ptr_eq(&current.origin, &snapshot.origin),
                    "BUG: runtime received another host's preference source"
                );
                if current.revision >= snapshot.revision {
                    return;
                }
            }
        }
        *self.preferences.borrow_mut() = Some(snapshot.clone());
        // Preference delivery can invoke native getters and wakes. All clocks
        // observe the accepted host value before the first such callout.
        for presentation in self.presentations.iter() {
            presentation
                .haptics()
                .set_preference(snapshot.values.haptics() != Some(false));
            presentation.set_system_motion(system_motion(presentation, &snapshot.values));
            if motion_changed {
                presentation.mark_redraw_pending();
            }
        }
        let mut first_failure = FirstPanic::new();
        for presentation in self.presentations.iter() {
            // A presentation's refresh runs contained so the others are refreshed.
            first_failure.contain(|| {
                refresh(presentation, &snapshot.values, self.clock.now(), true);
            });
            // The host tells the interval of a machine that saves energy, or does no more, with
            // the window's next frame, and nothing else tells the tracks that move meanwhile.
            let tracks_wait = saver_changed && presentation.tracks_move_each().is_some();
            // The window's surface takes the stripes of its text with its next frame.
            if motion_changed || tracks_wait || smoothing_changed {
                // A redraw request runs contained so other presentations are refreshed.
                first_failure.contain(|| self.request_redraw_for(presentation));
            }
        }
        if self.begin_recorded_input() {
            self.record_preferences(snapshot.revision, Arc::clone(&snapshot.values));
        }
        first_failure.resume();
    }

    /// Apply `values` as this runtime's next system-preference revision, as
    /// a host's preference source delivers one, for a headless host with no
    /// preference source of its own.
    #[cfg(feature = "testing")]
    #[doc(hidden)]
    pub fn apply_system_preferences_for_test(&self, values: SystemPreferences) {
        let snapshot = {
            let current = self.preferences.borrow();
            SystemPreferencesSnapshot {
                origin: current
                    .as_ref()
                    .map_or_else(|| Rc::new(()), |current| Rc::clone(&current.origin)),
                // A saturated revision would equal the current one and be
                // dropped as stale; running out is a broken test, not a value.
                revision: current.as_ref().map_or(1, |current| {
                    current
                        .revision
                        .checked_add(1)
                        .expect("BUG: test preference revisions exhausted")
                }),
                values: Arc::new(values),
            }
        };
        self.apply_preferences(snapshot);
    }
}

#[cfg(test)]
pub(crate) fn checked_geometry_refusal_acknowledges_the_query_and_keeps_safe_admission() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::gesture::GestureSettings;
    use flui_interaction::{
        events::{PointerEventExt, PointerKind},
        testing::input::{pointer_down, pointer_move, pointer_up},
    };
    use flui_interaction::{
        gesture::{GestureArena, GestureRecognizer, TapGestureRecognizer},
        pointer::PointerDispatch,
    };
    use flui_platform::Distance;
    use std::cell::Cell;
    let baseline = GestureSettings::default()
        .try_with_touch_slop(10.0)
        .expect("hit slop")
        .try_with_pan_slop(20.0)
        .expect("pan ratio two");
    let profiles = GestureProfiles::from(baseline.clone());
    let old_geometry = GestureGeometry::new(DevicePixelRatio::ONE)
        .with_touch_slop(Distance::try_new(2.0).expect("touch slop"));
    let preferences =
        GesturePreferences::default().with_long_press_timeout(Duration::from_millis(200));
    for changed_context in [false, true] {
        let mut state = GeometryProjection::default();
        assert!(
            state
                .accept(
                    &profiles,
                    &GesturePreferences::default(),
                    Ok(Some(old_geometry))
                )
                .is_none()
        );
        if changed_context {
            state.context = DevicePixelRatio::try_new(2.0).expect("ratio");
        }
        state.pending = Some(QueryDebt {
            barrier: Rc::clone(&state.barrier),
            deadline: web_time::Instant::now(),
            delay: Duration::from_millis(100),
        });
        let refused = GestureGeometry::new(state.context)
            .with_touch_slop(Distance::try_new(f64::MAX).expect("finite native distance"));
        assert!(
            state
                .accept(&profiles, &preferences, Ok(Some(refused)))
                .is_some(),
            "ratio multiplication must refuse the otherwise valid native reading"
        );
        assert!(
            state.next_wake().is_none(),
            "successful read cannot leave a deterministic retry loop"
        );
        let settings = GestureSettings::resolve_preferences(
            &baseline,
            &preferences,
            state.geometry().as_ref(),
        )
        .expect("safe fallback");
        assert_eq!(
            settings.long_press_timeout(),
            Duration::from_millis(200),
            "geometry refusal cannot roll accepted timing back"
        );
        let taps = Rc::new(Cell::new(0));
        let output = Rc::clone(&taps);
        let arena = GestureArena::new();
        let tap = TapGestureRecognizer::builder(arena.clone())
            .settings(settings)
            .on_tap(move |_| output.set(output.get() + 1))
            .build();
        let down = pointer_down(Offset::new(40.0, 40.0), PointerKind::Touch).expect("down");
        tap.add_pointer(PointerDispatch::at_root(&down));
        arena.close(down.pointer_id().expect("contact"));
        arena.drain_deferred_resolutions();
        for event in [
            pointer_move(Offset::new(45.0, 40.0), PointerKind::Touch).expect("move"),
            pointer_up(Offset::new(45.0, 40.0), PointerKind::Touch).expect("up"),
        ] {
            tap.handle_event(PointerDispatch::at_root(&event));
            arena.drain_deferred_resolutions();
        }
        assert_eq!(
            taps.get(),
            usize::from(changed_context),
            "same context retains native2; changed context admits baseline10 without publishing a partial overflowing profile"
        );
        assert!(state.accept(&profiles, &preferences, Ok(None)).is_none());
        let restored = GestureSettings::resolve_preferences(
            &baseline,
            &preferences,
            state.geometry().as_ref(),
        )
        .expect("restored baseline");
        assert_eq!(
            restored,
            GestureSettings::resolve_preferences(&baseline, &preferences, None)
                .expect("timing-only projection"),
            "healthy absence restores the entire baseline with latest timing"
        );
    }
}
