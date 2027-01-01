//! The state the callbacks of a mounted scene share: its rules, its place, its
//! channel leaf and its inertia, and the operations that apply gestures to them.

#[cfg(doc)]
use super::input::WheelScaleGate;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_animation::Tolerance;
use flui_foundation::geometry::{Axis, Offset, Size, Vec2};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_interaction::pointer::WheelPreferencesProvider;
use flui_platform::input::keyboard::{ImeComposition, Key, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{ScrollEvent, ScrollPhase};
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::PostFrameHandle;
use flui_semantics::ScrollUnit as SemanticsScrollUnit;

use super::controller::{RouteFrom, SceneController, SceneGuide, SceneMove};
use super::input::{PanAxis, PanIntent, ZoomIntent};
use super::leaf::{ContactlessInput, GestureTracking, SceneLeaf};
use super::readings::Readings;
use super::rules::{AppliedStep, SceneReading, SceneRules, SceneStep};
use super::run::{SceneRun, Trip};
use super::stretch::{SceneStretch, Travel};
use super::{KEY_STEP, OnSceneEvent, PAGE_FRACTION, SceneGestures, SceneInput};
use crate::CommandHandle;
use crate::command_modifiers::command_modifiers;
use crate::scroll::WheelScrollDistances;
use crate::scroll::nested::{
    ScrollCause, ScrollDevice, ScrollEndReason, presentation_device_pixel_ratio,
};
use crate::scroll::wheel_axis_delta;

/// Everything the callbacks of a mounted scene share. It lives in the element's
/// state; every callback holds it, so a rebuild between two events of one
/// gesture continues that gesture under the new configuration.
pub(super) struct MountedScene<R: SceneRules> {
    pub(super) controller: RefCell<SceneController<R::Place>>,
    pub(super) rules: RefCell<R>,
    pub(super) input: Cell<SceneInput>,
    pub(super) on_event: RefCell<Option<OnSceneEvent<R::Place>>>,
    /// Acquired in lifecycle hooks, read only from event callbacks.
    pub(super) pipeline: RefCell<Option<PipelineCell>>,
    /// Checks a run against the layout after each frame.
    pub(super) post_frame: RefCell<Option<PostFrameHandle>>,
    pub(super) gesture: GestureTracking,
    pub(super) leaf: SceneLeaf,
    pub(super) run: SceneRun<R>,
    /// Where a double tap happened, for the zoom it performs.
    pub(super) focal_hint: Cell<Option<Offset<f64>>>,
    /// Performs the first command of the alternatives, resolved below the
    /// scene's own actions.
    pub(super) command: RefCell<Option<CommandHandle>>,
    /// The focus node of the alternatives' row, which a contact on the
    /// scene focuses so its keys work next.
    pub(super) row_focus: RefCell<Option<Rc<FocusNode>>>,
    /// What the gesture pulled past the bounds, unresisted.
    travel: Cell<Travel>,
    /// What is shown past the bounds.
    stretch: Cell<SceneStretch>,
    /// While a stretch shows: the place inside the bounds under it, and the
    /// one published with the stretch.
    stretched: Cell<Option<(R::Place, R::Place)>>,
    /// Says that the scene moves while a gesture holds it (ADR-0425 §2).
    pub(super) hold: Cell<Option<SceneMove<R::Place>>>,
    /// What the node of assistive technology builds on.
    pub(super) readings: Readings,
}

impl<R: SceneRules> SceneGuide<R::Place> for MountedScene<R> {
    fn shows(&self, controller: &SceneController<R::Place>) -> bool {
        self.controller().ptr_eq(controller)
    }

    fn size(&self) -> Option<Size<f64>> {
        self.view()
    }

    fn ticks(&self) -> bool {
        self.run.ticks() && self.post_frame.borrow().is_some()
    }

    fn go(self: Rc<Self>, from: RouteFrom<R::Place>, size: Size<f64>) {
        // Before anything ends: a route is code of the application.
        let trip = Trip::new(from, self.base(), size);
        self.controller().hand_over(|| {
            self.end_runs();
            self.collapse();
            // Who heard of an end, or of the scene coming back inside its bounds, may have sent
            // it elsewhere since: the newer way stands.
            if !self.controller().is_running() {
                self.run.travel(&self, trip, size);
            }
        });
    }
}

impl<R: SceneRules> MountedScene<R> {
    pub(super) fn new(view: &SceneGestures<R>, run: SceneRun<R>) -> Self {
        Self {
            controller: RefCell::new(view.controller.clone()),
            rules: RefCell::new(view.rules.clone()),
            input: Cell::new(view.input),
            on_event: RefCell::new(view.on_event.clone()),
            pipeline: RefCell::new(None),
            post_frame: RefCell::new(None),
            gesture: GestureTracking::default(),
            leaf: SceneLeaf::default(),
            run,
            focal_hint: Cell::new(None),
            command: RefCell::new(None),
            row_focus: RefCell::new(None),
            travel: Cell::new(Travel::default()),
            stretch: Cell::new(SceneStretch::default()),
            stretched: Cell::new(None),
            hold: Cell::new(None),
            readings: Readings::default(),
        }
    }

    pub(super) fn controller(&self) -> SceneController<R::Place> {
        self.controller.borrow().clone()
    }

    pub(super) fn rules(&self) -> R {
        self.rules.borrow().clone()
    }

    pub(super) fn on_event(&self) -> Option<OnSceneEvent<R::Place>> {
        self.on_event.borrow().clone()
    }

    /// Hear the changes of `controller` from now on, in place of the one before.
    pub(super) fn follow(self: &Rc<Self>, controller: &SceneController<R::Place>) {
        let core = Rc::downgrade(self);
        self.readings.follow(&*controller.listenable(), move || {
            core.upgrade()
                .is_none_or(|core| core.readings.has(core.reading()))
        });
        let guide = Rc::downgrade(self);
        controller.shown_by(guide);
    }

    /// A gesture holds the scene until the hold is taken off.
    pub(super) fn take_hold(&self) {
        let controller = self.controller();
        controller.hand_over(|| {
            let hold = controller.begin_move();
            drop(self.hold.replace(Some(hold)));
        });
    }

    /// Ends what moves the scene by itself, for a gesture or a step that moves it now. A stretch
    /// this view was taking back stays as it shows; one of another view goes.
    pub(super) fn preempt(&self) {
        self.end_runs();
        // Neither shares the scene with a way that somebody answered the end with.
        self.controller().retire();
    }

    /// Ends the runs under way now, and none that somebody answers their end with.
    pub(super) fn end_runs(&self) {
        let of_any_view = self.controller().running();
        self.run.stop(ScrollEndReason::Preempted);
        if let Some(run) = of_any_view {
            run.retire();
        }
    }

    /// The size of the view, or `None` before it is mounted and laid out.
    pub(super) fn view(&self) -> Option<Size<f64>> {
        let owner = self.pipeline.borrow().clone()?;
        let render_id = self.leaf.plane.anchor().get()?;
        owner.with(|owner| owner.box_size(render_id))
    }

    /// How large the scene is shown now, past its bounds too.
    pub(super) fn reading(&self) -> SceneReading {
        self.rules().reading(self.controller().place())
    }

    /// Where `step` leads from the place inside the bounds, as the rules take it.
    pub(super) fn after(&self, step: SceneStep) -> Option<AppliedStep<R::Place>> {
        let view = self.view()?;
        self.rules().after(self.base(), step, view)
    }

    /// Where the scene is after `way`, as far as its rules let: the forecast of a fling. `None`
    /// where they say nothing of it.
    pub(super) fn ahead(&self, way: Offset<f64>, view: Size<f64>) -> Option<R::Place> {
        self.rules()
            .after(self.base(), SceneStep::Pan(way), view)
            .map(|taken| taken.place)
    }

    /// How near its end a coast is at rest: half a pixel of the display it is on.
    pub(super) fn rest_tolerance(&self) -> Tolerance {
        let pipeline = self.pipeline.borrow().as_ref().map(PipelineCell::downgrade);
        Tolerance::for_device_pixel_ratio(presentation_device_pixel_ratio(pipeline.as_ref()))
    }

    /// `delta` limited to the axes the scene pans now.
    pub(super) fn lock(&self, delta: Offset<f64>) -> Offset<f64> {
        match self.input.get().pan_axis {
            PanAxis::Free => delta,
            PanAxis::Horizontal => align_to_axis(delta, Axis::Horizontal),
            PanAxis::Vertical => align_to_axis(delta, Axis::Vertical),
            PanAxis::Aligned => self
                .gesture
                .current_axis
                .get()
                .map_or(delta, |axis| align_to_axis(delta, axis)),
        }
    }

    /// The place inside the bounds: the published one without the stretch shown
    /// past them. A place written from outside since replaces the stretch.
    pub(super) fn base(&self) -> R::Place {
        let place = self.controller().place();
        match self.stretched.get() {
            Some((base, published)) if published == place => base,
            Some(_) => {
                self.relax();
                place
            }
            None => place,
        }
    }

    /// What is shown past the bounds: nothing, once a place was written from outside.
    pub(super) fn stretch(&self) -> SceneStretch {
        let _ = self.base();
        self.stretch.get()
    }

    /// Show `stretch` over the place inside the bounds; the place published.
    pub(super) fn show_stretch(&self, stretch: SceneStretch) -> R::Place {
        let base = self.base();
        self.stretch.set(stretch);
        self.publish(base)
    }

    /// Let go of what is pulled past the bounds, and show the place inside them.
    pub(super) fn rest(&self) {
        let base = self.base();
        self.relax();
        let _ = self.publish(base);
    }

    /// Forget the stretch without publishing anything.
    pub(super) fn relax(&self) {
        self.travel.set(Travel::default());
        self.stretch.set(SceneStretch::default());
        self.stretched.set(None);
    }

    /// Publish `base`, a place inside the bounds, with the stretch over it. A
    /// stretch the rules can not show is dropped. Returns the place published.
    fn publish(&self, base: R::Place) -> R::Place {
        let stretch = self.stretch.get();
        let shown = if stretch.is_rest() {
            None
        } else {
            self.rules().stretched(base, stretch)
        };
        let controller = self.controller();
        if let Some(shown) = shown {
            self.stretched.set(Some((base, shown)));
            controller.move_to(shown);
            shown
        } else {
            self.relax();
            controller.move_to(base);
            base
        }
    }

    /// Bring the scene back inside the bounds at once.
    pub(super) fn collapse(&self) {
        if self.stretched.get().is_some() {
            self.rest();
        }
    }

    /// A path that is no gesture moves the scene: the motion stops and the
    /// scene is inside its bounds.
    pub(super) fn interrupt(&self) {
        self.preempt();
        self.collapse();
    }

    /// A gesture starts over a snap-back: it continues from where the scene
    /// shows.
    pub(super) fn catch_stretch(&self) {
        let stretch = self.stretch();
        if stretch.is_rest() {
            self.travel.set(Travel::default());
            return;
        }
        let Some(view) = self.view() else {
            self.collapse();
            return;
        };
        self.travel.set(stretch.travel(view.width, view.height));
    }

    /// Show the travel through the rubber band, the scale part about `focal`.
    pub(super) fn show_travel(&self, base: R::Place, focal: Offset<f64>) {
        let Some(view) = self.view() else {
            return;
        };
        self.stretch.set(SceneStretch::of(
            self.travel.get(),
            focal,
            view.width,
            view.height,
        ));
        self.publish(base);
    }

    /// Move the scene by `wanted` points within its bounds and
    /// return how far it moved toward `wanted` on each axis. With `commit`
    /// false, only measure.
    pub(super) fn translate(&self, wanted: Offset<f64>, commit: bool) -> Offset<f64> {
        if wanted == Offset::ZERO || !wanted.is_finite() {
            return Offset::ZERO;
        }
        let Some(view) = self.view() else {
            return Offset::ZERO;
        };
        if !view.is_finite() || view.width <= 0.0 || view.height <= 0.0 {
            return Offset::ZERO;
        }
        let before = self.base();
        let Some(taken) = self.rules().after(before, SceneStep::Pan(wanted), view) else {
            return Offset::ZERO;
        };
        if commit && taken.place != before {
            self.publish(taken.place);
        }
        taken.pan
    }

    /// The scene's part of a channel step `offer` (physical channel axes:
    /// the scene moves against it). On the axes `held` names, those the
    /// scene holds for a contact, what the bounds stop is pulled past
    /// them through the rubber band and consumed whole.
    pub(super) fn consume(&self, offer: Vec2, held: [bool; 2]) -> Vec2 {
        if !self.input.get().pan_enabled {
            return Vec2::ZERO;
        }
        let wanted = self.lock(Offset::new(-offer.x, -offer.y));
        if held == [false, false] {
            let moved = self.translate(wanted, true);
            return Vec2::new(-moved.dx, -moved.dy);
        }
        // First: a place written from outside takes the stretch and its travel away.
        let _ = self.base();
        let mut travel = self.travel.get();
        let carried = |axis: usize, value: f64| if held[axis] { value } else { 0.0 };
        let total = Offset::new(
            wanted.dx + carried(0, travel.pan.dx),
            wanted.dy + carried(1, travel.pan.dy),
        );
        let moved = self.translate(total, true);
        let past = |axis: usize, total: f64, moved: f64| {
            let past = total - moved;
            if held[axis] && past.abs() > 1e-9 && past.is_finite() {
                past
            } else {
                0.0
            }
        };
        travel.pan = Offset::new(past(0, total.dx, moved.dx), past(1, total.dy, moved.dy));
        self.travel.set(travel);
        let focal = self.stretch.get().focal;
        self.show_travel(self.base(), focal);
        let consumed = Offset::new(
            if held[0] { wanted.dx } else { moved.dx },
            if held[1] { wanted.dy } else { moved.dy },
        );
        Vec2::new(-consumed.dx, -consumed.dy)
    }

    /// A pinch step: scale by `exp(log_scale)` and turn about `focal`. The
    /// scene follows within its bounds; what a bound of the scale stops goes
    /// into the rubber band, shown about `focal`.
    pub(super) fn pinch(&self, focal: Offset<f64>, log_scale: f64, turn: f64) {
        if !log_scale.is_finite() {
            return;
        }
        // First: a place written from outside takes the stretch and its travel away.
        let _ = self.base();
        let mut travel = self.travel.get();
        let total = travel.log_scale + log_scale;
        let Some(taken) = self.after(SceneStep::Pinch {
            focal,
            pan: Offset::ZERO,
            log_scale: total,
            turn,
        }) else {
            return;
        };
        let past = total - taken.log_scale;
        travel.log_scale = if past.is_finite() && past.abs() > 1e-9 {
            past
        } else {
            0.0
        };
        self.travel.set(travel);
        self.show_travel(taken.place, focal);
    }

    /// One step of `intent` toward a side, as its own assistive sequence.
    pub(super) fn pan_step(&self, intent: PanIntent) -> bool {
        let Some(view) = self.view() else {
            return false;
        };
        let step = |dimension: f64| KEY_STEP.min((dimension * PAGE_FRACTION).max(0.0));
        let available = match intent {
            PanIntent::Left => Vec2::new(-step(view.width), 0.0),
            PanIntent::Right => Vec2::new(step(view.width), 0.0),
            PanIntent::Up => Vec2::new(0.0, -step(view.height)),
            PanIntent::Down => Vec2::new(0.0, step(view.height)),
        };
        self.interrupt();
        self.leaf
            .one_shot(ScrollDevice::Assistive, available, |offer| {
                self.consume(offer, [false, false])
            })
            != Vec2::ZERO
    }

    /// The middle of the view.
    pub(super) fn middle(&self) -> Option<Offset<f64>> {
        self.view()
            .map(|view| Offset::new(view.width * 0.5, view.height * 0.5))
    }

    /// Scale by `step`, one that no contact holds. Returns whether the scene moved.
    pub(super) fn zoom(&self, step: SceneStep) -> bool {
        if !self.input.get().scale_enabled {
            return false;
        }
        let before = self.base();
        let Some(taken) = self.after(step) else {
            return false;
        };
        if taken.place == before {
            return false;
        }
        self.publish(taken.place);
        true
    }

    /// One zoom step for `intent`, about the double tap's point if one
    /// performed it.
    pub(super) fn zoom_step(&self, way: ZoomIntent) -> bool {
        let focal = self.focal_hint.take().or_else(|| self.middle());
        self.interrupt();
        focal.is_some_and(|focal| self.zoom(SceneStep::Notch { focal, way }))
    }

    /// Pan one assistive step toward `direction` (a physical channel unit
    /// vector), by an item or a page. Returns whether it moved.
    pub(super) fn assistive_pan(&self, direction: Vec2, unit: SemanticsScrollUnit) -> bool {
        let Some(view) = self.view() else {
            return false;
        };
        let distance = |dimension: f64| {
            let page = (dimension * PAGE_FRACTION).max(0.0);
            match unit {
                SemanticsScrollUnit::Page => page,
                _ => KEY_STEP.min(page),
            }
        };
        let available = Vec2::new(
            direction.x * distance(view.width),
            direction.y * distance(view.height),
        );
        self.interrupt();
        self.leaf
            .one_shot(ScrollDevice::Assistive, available, |offer| {
                self.consume(offer, [false, false])
            })
            != Vec2::ZERO
    }

    /// An arrow key: one step of the keyboard sequence its press began.
    pub(super) fn key_pan(
        &self,
        event: &flui_platform::input::keyboard::KeyEvent,
    ) -> KeyEventResult {
        if event.state == KeyState::Up {
            self.leaf.key_released(event.code);
            return KeyEventResult::Ignored;
        }
        if event.composition == ImeComposition::Active
            || !command_modifiers(event.modifiers).is_empty()
        {
            return KeyEventResult::Ignored;
        }
        let direction = match &event.key {
            Key::Named(NamedKey::ArrowLeft) => Vec2::new(-1.0, 0.0),
            Key::Named(NamedKey::ArrowRight) => Vec2::new(1.0, 0.0),
            Key::Named(NamedKey::ArrowUp) => Vec2::new(0.0, -1.0),
            Key::Named(NamedKey::ArrowDown) => Vec2::new(0.0, 1.0),
            _ => return KeyEventResult::Ignored,
        };
        let Some(view) = self.view() else {
            return KeyEventResult::Ignored;
        };
        let step = |dimension: f64| KEY_STEP.min((dimension * PAGE_FRACTION).max(0.0));
        let available = Vec2::new(
            direction.x * step(view.width),
            direction.y * step(view.height),
        );
        let repeated = event.state == KeyState::Down(KeyPress::AutoRepeat);
        let id = match self.leaf.key_sequence(event.code) {
            Some(id) if repeated => Some(id),
            _ => self.leaf.mint(),
        };
        self.interrupt();
        let consumed = match id {
            Some(id) => self.leaf.contactless_step(
                id,
                ScrollDevice::Keyboard,
                ContactlessInput::Key(event.code),
                ScrollCause::UserInput,
                available,
                |offer| self.consume(offer, [false, false]),
            ),
            None => self.consume(available, [false, false]),
        };
        if consumed == Vec2::ZERO {
            KeyEventResult::Ignored
        } else {
            KeyEventResult::Handled
        }
    }

    /// A plain wheel tick or a trackpad scroll under
    /// [`WheelScaleGate::CtrlWheel`]: a step of the binding's latch, which
    /// the scene starts only when it can move.
    pub(super) fn wheel_pan(
        &self,
        data: &ScrollEvent,
        wheel: Option<&WheelPreferencesProvider>,
    ) -> bool {
        if !self.input.get().pan_enabled {
            return false;
        }
        let Some(view) = self.view() else {
            return false;
        };
        let preferences = wheel.map_or_default(WheelPreferencesProvider::snapshot);
        let distances = WheelScrollDistances::default();
        let available = Vec2::new(
            wheel_axis_delta(Axis::Horizontal, data, view.width, &preferences, distances),
            wheel_axis_delta(Axis::Vertical, data, view.height, &preferences, distances),
        );
        if available == Vec2::ZERO {
            return false;
        }
        let Some(id) = self.leaf.dispatched_or_mint() else {
            return false;
        };
        if !self.leaf.leads(id)
            && self.translate(self.lock(Offset::new(-available.x, -available.y)), false)
                == Offset::ZERO
        {
            return false;
        }
        self.interrupt();
        let cause = match data.phase {
            Some(
                ScrollPhase::MomentumBegan
                | ScrollPhase::MomentumChanged
                | ScrollPhase::MomentumEnded,
            ) => ScrollCause::Momentum,
            _ => ScrollCause::UserInput,
        };
        let pointer = data.position.get();
        let pointer = Offset::new(pointer.x, pointer.y);
        let device = ScrollDevice::Pointer {
            kind: data.pointer.kind,
            device: data.pointer.device,
        };
        let _ = self.leaf.contactless_step(
            id,
            device,
            ContactlessInput::Wheel(pointer),
            cause,
            available,
            |offer| self.consume(offer, [false, false]),
        );
        true
    }
}

/// Locks a [`PanAxis::Aligned`] drag to whichever axis dominates `delta`.
/// `delta` must be non-zero (callers only invoke this on real movement).
pub(super) fn dominant_axis(delta: Offset<f64>) -> Axis {
    if delta.dx.abs() > delta.dy.abs() {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

/// Zeroes out the off-axis component of `delta`.
pub(super) fn align_to_axis(delta: Offset<f64>, axis: Axis) -> Offset<f64> {
    match axis {
        Axis::Horizontal => Offset::new(delta.dx, 0.0),
        Axis::Vertical => Offset::new(0.0, delta.dy),
    }
}
