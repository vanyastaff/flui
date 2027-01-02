//! [`Scrollable`] — gesture-driven interactive scroll widget.
//!
//! `Scrollable` composes:
//! - A [`GestureDetector`] whose drag runs on the scroll axis and turns its
//!   motion into steps of the nested scroll channel.
//! - The viewport its caller builds (a [`Viewport`](crate::Viewport) over
//!   slivers), sharing the controller's `ScrollPosition` (not a pushed
//!   pixel value).
//!
//! # One offset primitive (ADR-0209)
//!
//! Every change of the offset is a step of an input sequence dispatched
//! through the scrollable's nested scroll chain ([`crate::scroll::nested`]):
//! a drag (`UserInput`, under the contact's sequence), a wheel or trackpad
//! packet (`UserInput` or `Momentum`, under the binding's latch), an
//! assistive scroll action (`UserInput`), a fling or a settle
//! (`SideEffect`, under the sequence that released it), and a controller
//! jump, animation or reveal (`Programmatic`). The mounted scrollable's
//! `ScrollOwner` (`scroll_owner.rs`) is that chain's leaf for its own input,
//! and a participant of the chains of the scrollables inside it.
//!
//! # Scrolling is a layout event, not a build event
//!
//! The viewport subscribes to the offset and marks itself needing layout
//! (`crates/flui-objects/src/sliver/viewport/subscribed_offset.rs`), so a scroll re-lays out the
//! viewport and rebuilds nothing. The one thing that needs the controller's
//! notify is servicing an `animate_to`/`jump_to` command, a listener installed
//! alongside the fling ones (`install_command_listener`).
//!
//! # Runs
//!
//! A release starts a `ScrollPhysics` ballistic simulation (or a run to a
//! [`SnapPolicy`] target) on the scrollable's one
//! `AnimationController`, registered with the ambient [`AnimationRegistryScope`] so the
//! binding ticks it each frame. Each tick is a step of the sequence that
//! released it. A run that reaches a hard extent with velocity to spare
//! offers the residual to the chain above (`post_fling`), and an accepting
//! scrollable runs it under the same sequence.
//!
//! A drag start halts any run, so grabbing a moving list stops it; a press on
//! a moving list holds it (ADR-0208 rule 4).
//!
//! # Gesture orientation
//!
//! Drag deltas and fling velocities are oriented by the resolved
//! [`AxisDirection`] (see [`Scrollable::axis_direction`]), not the bare
//! [`Axis`] alone: a horizontal `Scrollable` under an RTL ambient
//! `Directionality` resolves `RightToLeft` and flips the sign relative to
//! the default `LeftToRight` case.
//!
//! # `animate_to` servicing (ADR-0037)
//!
//! [`ScrollController::animate_to`]/[`jump_to`](ScrollController::jump_to)
//! don't drive the animation controller directly — they queue a command (see
//! `scroll_controller.rs`'s module docs) that this widget services from a
//! listener on the controller's own notify. Reusing the one
//! `AnimationController` means a drag start cancels a running `animate_to`
//! for free, and `jump_to` queues an explicit cancel for the same reason.
//!
//! # One position per controller
//!
//! `ScrollPosition` is merged into `ScrollController` (v1 restriction: one
//! position per controller).

use flui_foundation::{CreationSite, RenderId, Subscription};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationStatus, DrivenController,
};
use flui_foundation::Listenable;
use flui_foundation::geometry::{Axis, DevicePixelRatio, Point, Rect, Size, Vec2};
use flui_foundation::panic::FirstPanic;
use flui_interaction::gesture::PointerGestures;
use flui_interaction::pointer::HitTestBehavior;
use flui_rendering::constraints::AxisDirection;
use flui_rendering::pipeline::{PipelineOwner, WeakPipelineCell};
use flui_rendering::view::ScrollPosition;
use flui_view::prelude::{StatefulView, StatelessView};
use flui_view::{
    BoxedView, BuildContext, Child, EventContext, IntoView, LifecycleContext, ViewExt, ViewState,
};

use crate::command_modifiers::command_modifiers;
use crate::interaction::ContactAdmission;
use crate::interaction::focus_as_asked;
use crate::interaction::focus_reveal::{
    FocusRevealScope, RevealTarget, SharedRevealTarget, reveal_distance, reveal_distance_clear_by,
    room_under,
};
use crate::localization::{
    MessageText, WidgetsMessages, axis_direction_from_axis_reverse_and_directionality,
};
use crate::scroll::config::CountedItems;
use crate::scroll::drag_autoscroll::{DragAutoscroll, DragAutoscrollAnchor};
use crate::scroll::nested::{
    NestedScrollScope, ScrollCause, ScrollDevice, presentation_device_pixel_ratio,
};
use crate::scroll::scroll_owner::{
    AT_TARGET, MoveOutcome, OwnerConfig, OwnerEnv, RunDemand, ScrollOwner,
};
use crate::scroll::{
    DefaultScrollBehavior, ScrollBehavior, ScrollBehaviorDetails, ScrollConfiguration,
    ScrollController, ScrollMetrics, ScrollView, ScrollViewConfig, ScrollableDetails,
    SharedScrollPhysics, SnapPolicy,
};
use crate::{DragSlot, Focus, FocusRing, GestureDetector, Listener, Semantics};
use flui_interaction::focus::{FocusNode, FocusNodeRegistration, KeyEventResult};
use flui_interaction::pointer::EventPropagation;
use flui_interaction::{
    events::PointerEvent,
    gesture::{GestureArena, GestureRecognizer, HoldEnd, HoldGestureRecognizer},
    pointer::{PointerDispatch, WheelPreferencesProvider},
};
use flui_objects::ScrollItems;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::keyboard::{
    Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, NamedKey,
};
use flui_platform::input::pointer::TouchpadHoldPhase;
use flui_platform::{
    WheelPreferences, WheelStep,
    input::keyboard::Modifiers,
    input::pointer::{ScrollEvent, ScrollPhase, ScrollPrecision, ScrollUnit},
};
use flui_semantics::{ActionOutcome, Reveal, ScrollUnit as SemanticsScrollUnit};
use flui_view::environment::AnimationRegistryScope;
use flui_view::environment::GestureArenaScope;

use super::anchored_drag::AnchoredLeaf;
use super::item_step::{CarriedDetents, ItemStep, StepUnit, WheelSource, wheel_steps};
use super::nested::WheelRest;
use super::scroll_controller::ScrollableHooks;
use super::scroll_controller::{WheelHandler, WheelPort};
use super::scroll_observer::{ObservedBy, ObservedScroll};
use super::scroll_position_scope::ScrollPositionScope;
use crate::anchored_box::AnchoredBox;

/// Authored logical distances used to resolve wheel input.
///
/// The defaults retain the framework's 53-pixel line step and use a 16-pixel
/// character step. These are application policy fallbacks, not measured line
/// heights or character widths. Applications can supply their content's policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelScrollDistances {
    line: f64,
    character: f64,
}

/// An authored wheel distance that cannot produce meaningful finite geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidWheelScrollDistance {
    /// The line distance is not finite and strictly positive.
    #[error("wheel line distance must be finite and strictly positive")]
    Line,
    /// The character distance is not finite and strictly positive.
    #[error("wheel character distance must be finite and strictly positive")]
    Character,
}

impl WheelScrollDistances {
    /// Author logical distances for translated lines and raw horizontal characters.
    ///
    /// # Errors
    /// Refuses zero, negative or nonfinite distances. Products are checked again
    /// when resolving a packet because finite inputs can overflow.
    pub fn try_new(line: f64, character: f64) -> Result<Self, InvalidWheelScrollDistance> {
        if !line.is_finite() || line <= 0.0 {
            return Err(InvalidWheelScrollDistance::Line);
        }
        if !character.is_finite() || character <= 0.0 {
            return Err(InvalidWheelScrollDistance::Character);
        }
        Ok(Self { line, character })
    }
}

impl Default for WheelScrollDistances {
    fn default() -> Self {
        Self {
            line: 53.0,
            character: 16.0,
        }
    }
}
/// The composition of the scrollable content: receives the [`Scrollable`]'s
/// shared [`ScrollPosition`] and returns the view to scroll.
///
/// `Rc`, not `Arc + Send + Sync`: a view is built and laid out on its owner
/// thread, so a closure that captures pre-built view content (an eager child
/// list) never needs to cross threads.
pub(crate) type ViewportBuilder = Rc<dyn Fn(ScrollPosition) -> BoxedView>;

// ---------------------------------------------------------------------------
// View (configuration)
// ---------------------------------------------------------------------------

/// The scroll gestures over a viewport of the caller's: drag, fling, wheel,
/// keys and assistive scroll actions, each a step of the nested scroll
/// channel that moves one shared [`ScrollPosition`].
///
/// The standard scroll views ([`ListView`](crate::ListView),
/// [`GridView`](crate::GridView), [`CustomScrollView`](crate::CustomScrollView),
/// [`SingleChildScrollView`](crate::SingleChildScrollView)) compose a `Scrollable` themselves; reach for it
/// directly only to scroll a viewport of your own. The closure given to
/// [`Scrollable::new`] receives the position and must hand it to the
/// viewport it builds ([`Viewport::new`](crate::Viewport::new)), so the
/// gestures drive what paints and the viewport's committed content extents
/// flow back into the same position. Its configuration is the
/// [`ScrollView`] builders.
///
/// Scrolling rebuilds nothing. A write of the controller's offset writer
/// notifies the shared [`ScrollPosition`], and the viewport, which
/// subscribes to it directly, marks itself needing layout; no element in
/// the subtree is dirtied. See this module's docs.
///
/// A `flui_view::environment::AnimationRegistryScope` must be above the `Scrollable` in the
/// tree (or provided by the application's binding) for fling, `animate_to` and notched-wheel
/// animations to advance. There is no wall-clock fallback: the animation
/// controller is built with `AnimationController::unbounded_without_ticker`
/// and registered with that scope. Drag updates and precise or unknown wheel
/// packets write the position directly and do not require animation ticks.
///
/// # Example
///
/// ```rust
/// use flui_animation::AnimationRegistry;
/// use flui_view::ViewExt;
/// use flui_view::environment::AnimationRegistryScope;
/// use flui_widgets::{ScrollController, ScrollView, Scrollable, SizedBox, SliverToBoxAdapter, Viewport};
///
/// let controller = ScrollController::new();
///
/// let view = AnimationRegistryScope::new(
///     AnimationRegistry::new(),
///     Scrollable::new(|position| {
///         Viewport::new(position, (SliverToBoxAdapter::new().child(SizedBox::new(300.0, 1400.0)),))
///             .boxed()
///     })
///     .controller(controller),
/// );
/// ```
#[derive(Clone, StatefulView)]
pub struct Scrollable {
    /// How the content scrolls (see [`ScrollView`]).
    config: ScrollViewConfig,
    /// Overrides the resolved [`AxisDirection`] used to orient gesture
    /// deltas/velocity, bypassing this widget's own ambient-`Directionality`
    /// resolution. `None` (the default) resolves it the way the standard
    /// scroll views resolve their viewport's:
    /// [`axis_direction_from_axis_reverse_and_directionality`] against the
    /// configured axis and `reverse`. Set it when the composed viewport
    /// resolved its own `AxisDirection` another way (e.g.
    /// [`PageView`](crate::PageView)), passing that same value, so gesture
    /// orientation follows what the viewport paints.
    axis_direction: Option<AxisDirection>,
    /// The composition of the content to scroll.
    viewport: ViewportBuilder,
    /// Set when an [`AnchoredDrag`](super::AnchoredDrag) drives this
    /// scrollable: see [`Scrollable::anchored`].
    anchored: Option<AnchoredLeaf>,
    /// Set when a control scrolls its own content through this scrollable: see
    /// [`Scrollable::part_of_control`].
    part_of_control: bool,
    /// See [`Scrollable::leaves_keys`].
    leaves_keys: bool,
    /// See [`Scrollable::steps_aside_when_it_fits`].
    steps_aside_when_it_fits: bool,
    /// What an audit is told of the drag: see [`Scrollable::told_gestures`].
    told_gestures: PointerGestures,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for Scrollable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scrollable")
            .field("config", &self.config)
            .field("axis_direction", &self.axis_direction)
            .field("anchored", &self.anchored.is_some())
            .field("part_of_control", &self.part_of_control)
            .field("leaves_keys", &self.leaves_keys)
            .field("steps_aside_when_it_fits", &self.steps_aside_when_it_fits)
            .finish_non_exhaustive()
    }
}

impl ScrollView for Scrollable {
    fn scroll_config_mut(&mut self) -> &mut ScrollViewConfig {
        &mut self.config
    }
}

impl Scrollable {
    /// A vertical `Scrollable` over the viewport `viewport` builds, with
    /// clamping physics and a position of its own, which it keeps across
    /// rebuilds for as long as it is mounted. Call
    /// [`ScrollView::controller`] to share the position with a
    /// [`Scrollbar`](super::Scrollbar) beside it or to read the offset programmatically;
    /// a bar over it finds the position by itself.
    #[track_caller]
    pub fn new(viewport: impl Fn(ScrollPosition) -> BoxedView + 'static) -> Self {
        Self::with_config(ScrollViewConfig::default(), Rc::new(viewport))
    }

    /// The scrollable a standard scroll view composes: its own configuration
    /// over its own viewport.
    #[track_caller]
    pub(crate) fn with_config(config: ScrollViewConfig, viewport: ViewportBuilder) -> Self {
        Self {
            config,
            axis_direction: None,
            viewport,
            anchored: None,
            part_of_control: false,
            leaves_keys: false,
            steps_aside_when_it_fits: false,
            told_gestures: PointerGestures::ALL,
            site: CreationSite::here(),
        }
    }

    /// Override the resolved [`AxisDirection`] gestures are oriented by
    /// (default: `None`, resolved from the configured axis, `reverse` and the
    /// ambient `Directionality` — see the field docs). Pass the exact
    /// `AxisDirection` the composed viewport resolved for itself, so a drag
    /// in a given physical direction moves the offset the way that viewport
    /// actually paints.
    #[must_use]
    pub fn axis_direction(mut self, direction: AxisDirection) -> Self {
        self.axis_direction = Some(direction);
        self
    }

    /// Drive this scrollable as an [`AnchoredDrag`](super::AnchoredDrag)'s
    /// bounded leaf: its offset is the drag's, `leaf` hears every move and
    /// learns the owner. The composed content is not a scroll view, so no
    /// wheel, drop autoscroll, scroll semantics or position scope; the arrow
    /// keys along the axis move to the next anchor the way they point.
    #[must_use]
    pub(crate) fn anchored(mut self, leaf: AnchoredLeaf) -> Self {
        self.anchored = Some(leaf);
        self
    }

    /// The scrolling part of a control that holds the focus, handles the keys
    /// and publishes the semantics itself, as a text field of many lines
    /// does: this scrollable takes no focus when it is dragged, handles no
    /// key and publishes no node.
    #[must_use]
    pub(crate) fn part_of_control(mut self) -> Self {
        self.part_of_control = true;
        self
    }

    /// The lines of a menu that scroll: the focus stays on the line that has it when they are
    /// dragged, and every key is left to the menu, which goes from line to line.
    #[must_use]
    pub(crate) fn leaves_keys(mut self, leaves: bool) -> Self {
        self.leaves_keys = leaves;
        self
    }

    /// Whether a drag gives this scrollable the focus.
    fn takes_the_focus(&self) -> bool {
        !self.part_of_control && !self.leaves_keys
    }

    /// While the content fits, assistive technology reads it as though no scroll view held it, and a
    /// drag is left to what encloses this scrollable, such as a row swiped away along the same axis.
    #[must_use]
    pub(crate) fn steps_aside_when_it_fits(mut self, steps_aside: bool) -> Self {
        self.steps_aside_when_it_fits = steps_aside;
        if steps_aside {
            // Content that does not fit has the scroll actions of its node, which do what the drag
            // does; content that fits has no drag.
            self.told_gestures = PointerGestures::NONE;
        }
        self
    }

    /// What the drag of a control's own content is to an audit of the screen (ADR-0596 §3).
    #[must_use]
    pub(crate) fn told_gestures(mut self, told: PointerGestures) -> Self {
        self.told_gestures = told;
        self
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// An accepted wheel destination; identity also protects against reentrant
/// replacement while stopping or starting the shared animation controller.
struct WheelMotion {
    target: f64,
    generation: Cell<Option<u64>>,
}

/// Persistent state for [`Scrollable`].
///
/// Owns the ballistic fling [`AnimationController`] and its animation_registry
/// registration. The fling controller has effectively unbounded value range
/// (`f64::NEG_INFINITY` → `f64::INFINITY`) so pixel-space simulation values
/// are never clamped. A value listener on the controller pushes the live pixel
/// position into the [`ScrollController`] each tick.
pub struct ScrollableState {
    recognizer_owner: Rc<()>,
    /// The physics the behavior answered and what it was asked, so a
    /// rebuild under the same behavior, platform and axis keeps one physics.
    behavior_physics: Option<BehaviorAnswer>,
    /// The node arrow, page, space, Home and End keys reach this scrollable
    /// through, when it or something inside it has the focus.
    focus: Rc<FocusNode>,
    /// Ends the keyboard sequence a held key began when the key is cancelled
    /// instead of released here: focus moved to another unit meanwhile, or
    /// the window lost activation.
    _key_cancel: FocusNodeRegistration,
    /// The scroll controller from the current view configuration. Kept in
    /// state so the fling listener (installed by
    /// [`install_fling_listener`](ScrollableState::install_fling_listener))
    /// can reach it without re-capturing on every `build`. Updated in
    /// `did_update_view` BEFORE both `install_fling_listener` and
    /// `install_hooks` re-run — each always reads whatever this field
    /// currently holds, so a controller SWAP moves both onto the new
    /// controller in the same call.
    scroll_controller: ScrollController,
    hooks: Option<Rc<ScrollableHooks>>,
    /// The UI runtime's build phase, taken in `init_state`: the hooks hand it
    /// to the controller so `jump_to`/`animate_to` refuse during `build`.
    build_phase: flui_foundation::BuildPhase,
    /// The ballistic simulation driver. Bounds span `(NEG_INFINITY, INFINITY)`
    /// so pixel-space simulation positions are not clamped to `[0, 1]`.
    ///
    /// Created once in `create_state`; registered with the ambient
    /// `AnimationRegistryScope` in `init_state`; disposed in `dispose`.
    fling_controller: DrivenController,
    /// Registry identity for the scroll-specific cancel-on-clock-change policy.
    /// The driven controller alone owns its registration.
    fling_clock: Option<AnimationRegistry>,
    /// Withdraws the path of a run that `fling_clock` no longer moves in real time: nothing else would
    /// stop the screen from going on along it.
    pace_subscription: Option<Subscription>,
    /// Owner-local accepted wheel work, independent of the displayed pixels.
    wheel_motion: Rc<RefCell<Option<Rc<WheelMotion>>>>,
    /// The part of a detent turned since the last whole one, under a snap
    /// policy that counts in steps.
    carried_detents: Rc<CarriedDetents>,
    /// This scrollable's place in the nested scroll channel, for the
    /// current configuration (`scroll_owner.rs`).
    owner: Rc<RefCell<Option<Rc<ScrollOwner>>>>,
    /// The drop receiver that autoscrolls this scrollable while a drag
    /// hovers near its edges, registered by the anchor around the viewport.
    autoscroll: Rc<DragAutoscroll>,
    /// What every owner reads from the lifecycle: the arena and presets.
    env: Rc<OwnerEnv>,
    /// The hold a press on a moving scrollable joins its arena with
    /// (ADR-0208 rule 4), with the arena handle it was built for. A changed
    /// dependency keeps it unless the scope hands out another arena: a contact
    /// it holds outlives a rebuild. Created in
    /// `init_state`/`did_change_dependencies`.
    hold: Option<(GestureArena, Rc<HoldGestureRecognizer>)>,
    /// Value-listener ID on `fling_controller` that pushes pixels into
    /// `scroll_controller` each tick. Installed by
    /// [`install_fling_listener`](ScrollableState::install_fling_listener)
    /// (called from `init_state`, and re-run on every `did_update_view` so a
    /// controller swap moves it onto the new controller), removed in
    /// `dispose`.
    fling_listener_id: Option<flui_foundation::Subscription>,
    /// Owning status subscription on `fling_controller` that marks the shared
    /// `ScrollPosition` idle when the ballistic run settles or is stopped.
    /// Withdrawn before controller teardown or attachment replacement.
    fling_status_subscription: Option<Subscription>,
    /// Listener ID on the *scroll* controller that services an
    /// `animate_to`/`jump_to`-queued command
    /// (`ScrollOwner::service_pending_command`). Installed by
    /// [`install_command_listener`](ScrollableState::install_command_listener)
    /// alongside the fling listeners, re-run on `did_update_view` so a
    /// controller swap moves it, removed in `dispose`.
    ///
    /// This is the *only* thing `Scrollable` still needs a scroll notify for.
    /// The viewport's own re-layout comes from the render side: it
    /// subscribes to the offset directly.
    ///
    /// Stored *with* the listenable it was installed on, not just its id:
    /// `did_update_view` reassigns `scroll_controller` before the installers
    /// run, so a removal that read the field would detach from the incoming
    /// controller and leave the outgoing one holding the listener forever.
    command_listener: Option<flui_foundation::Subscription>,
    /// The presentation's pipeline, acquired in `init_state`/
    /// `did_change_dependencies`; a release reads its device pixel ratio so
    /// the ballistic run rests within half a device pixel.
    pipeline: Option<WeakPipelineCell>,
    /// This scrollable as the reveal scope of the focus inside it.
    reveal: Rc<ScrollReveal>,
    /// What `apply_view` resolved from the view and the ambient scopes, for
    /// `build` to read: the axis direction, the semantic mover (none for an
    /// anchored drag) and the label of the position control.
    applied_configuration: Option<AppliedConfiguration>,
    /// This scroll view's seats with the scroll observers over it (every
    /// scope up to the first that absorbs), held while it is at depth zero
    /// under them.
    observed_by: ObservedBy,
    /// This scroll view's wheel handling, for a bar over it; its handler
    /// is set on each build.
    wheel_port: Rc<WheelPort>,
}

/// A physics a [`ScrollBehavior`] answered, with the question: the behavior
/// asked (`None` for [`DefaultScrollBehavior`]) and the details.
struct BehaviorAnswer {
    behavior: Option<Rc<dyn ScrollBehavior>>,
    details: ScrollBehaviorDetails,
    physics: SharedScrollPhysics,
}

impl BehaviorAnswer {
    /// Whether this answers `behavior` about `details`.
    fn answers(
        &self,
        behavior: Option<&Rc<dyn ScrollBehavior>>,
        details: ScrollBehaviorDetails,
    ) -> bool {
        let same_behavior = match (&self.behavior, behavior) {
            (Some(held), Some(asked)) => Rc::ptr_eq(held, asked),
            (None, None) => true,
            _ => false,
        };
        same_behavior && self.details == details
    }
}

/// The configuration `ScrollableState::apply_view` hands to `build`.
#[derive(Clone)]
struct AppliedConfiguration {
    /// The pointer kinds whose drags and presses this scrollable admits.
    devices: PointerKindSet,
    axis_direction: AxisDirection,
    owner: Rc<ScrollOwner>,
    move_to: Option<SemanticMove>,
    position_label: MessageText,
    /// The behavior asked, `None` for [`DefaultScrollBehavior`], and the
    /// platform convention it was asked under.
    behavior: Option<Rc<dyn ScrollBehavior>>,
    platform: flui_platform::TargetPlatform,
}

impl std::fmt::Debug for ScrollableState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollableState")
            .field("scroll_controller", &self.scroll_controller)
            .field("fling_registered", &self.fling_controller.is_bound())
            .finish_non_exhaustive()
    }
}

impl StatefulView for Scrollable {
    type State = ScrollableState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // Unbounded: pixel values from the ballistic simulation are never
        // clamped — the simulation's own `is_done` terminates the run.
        // Unboundedness is a constructor fact, not a bound value:
        // `without_ticker_bounds` rejects a wide-open pair. No ticker:
        // `AnimationRegistry` drives this controller once registered below.
        let owner = Rc::new(RefCell::new(None));
        let env = Rc::new(OwnerEnv {
            serving: Rc::downgrade(&owner),
            ..OwnerEnv::default()
        });
        let fling_controller = AnimationController::builder(Duration::from_millis(1))
            .debug_label("Scrollable.fling")
            .behavior(flui_animation::AnimationBehavior::Preserve)
            .unbounded()
            .build_on(None);
        let demand = Rc::new(RunDemand(Rc::downgrade(&owner)));
        (fling_controller.controller()).set_tick_demand(Some(demand));
        let focus = FocusNode::with_debug_label("Scrollable");
        let cancelled = Rc::clone(&owner);
        let key_cancel = focus.register_on_key_cancel(Rc::new(move |press: &KeyEvent| {
            let owner: Option<Rc<ScrollOwner>> = cancelled.borrow().clone();
            if let Some(owner) = owner {
                owner.key_released(press.code);
            }
        }));

        ScrollableState {
            _key_cancel: key_cancel,
            recognizer_owner: Rc::new(()),
            behavior_physics: None,
            focus: Rc::clone(&focus),
            reveal: Rc::new(ScrollReveal::new(focus)),
            scroll_controller: self.config.controller.clone().unwrap_or_default(),
            hooks: None,
            build_phase: flui_foundation::BuildPhase::new(),
            fling_controller,
            fling_clock: None,
            pace_subscription: None,
            wheel_motion: Rc::new(RefCell::new(None)),
            carried_detents: Rc::default(),
            autoscroll: Rc::new(DragAutoscroll::new(Rc::clone(&owner))),
            owner,
            env,
            hold: None,
            fling_listener_id: None,
            fling_status_subscription: None,
            command_listener: None,
            pipeline: None,
            applied_configuration: None,
            observed_by: ObservedBy::new(ctx.rebuild_handle()),
            wheel_port: Rc::new(WheelPort::default()),
        }
    }
}

impl ScrollableState {
    fn bind_animation_registry(&mut self, ctx: &dyn LifecycleContext) {
        let incoming = AnimationRegistryScope::maybe_of(ctx);
        if AnimationRegistryScope::same_registry(self.fling_clock.as_ref(), incoming.as_ref()) {
            return;
        }
        self.fling_clock = incoming;
        if self.fling_clock.is_none() {
            self.wheel_motion.borrow_mut().take();
            // A missing clock must not jump a physical scroll to its unbound
            // settlement. A transfer between clocks preserves the accepted run.
            let _ = self.fling_controller.controller().stop();
        }
        if let Err(error) = self.fling_controller.rebind(self.fling_clock.as_ref()) {
            tracing::error!(%error, "Scrollable lost its frame registry");
        }
        self.pace_subscription = self.fling_clock.as_ref().map(|clock| {
            let (owner, fling) = (
                Rc::clone(&self.owner),
                self.fling_controller.controller().clone(),
            );
            clock.listen_pace(Rc::new(move || {
                let owner = owner.borrow().clone();
                if fling.screen_time().is_none()
                    && let Some(owner) = owner
                {
                    owner.writer().withdraw_path();
                }
            }))
        });
    }

    /// The owner serving `view`'s configuration under the chain above
    /// `ctx`: the current one when nothing it was created for changed, a
    /// new one otherwise, retiring the old into it. A new physics or snap
    /// policy value is taken in place, so a view that allocates one every
    /// time keeps its owner. Runs from `apply_view`, outside `build`: it
    /// services the command queued before any owner served the controller.
    fn owner(
        &self,
        view: &Scrollable,
        physics: &SharedScrollPhysics,
        axis_direction: AxisDirection,
        ctx: &dyn BuildContext,
    ) -> Rc<ScrollOwner> {
        let config = OwnerConfig {
            controller: self.scroll_controller.clone(),
            fling: self.fling_controller.controller().clone(),
            physics: physics.clone(),
            snap: view.config.snap.clone(),
            axis: view.config.scroll_direction,
            reversed: axis_direction.is_reversed(),
            overscroll: view.config.overscroll,
            parent: NestedScrollScope::parent_of(ctx),
        };
        let existing = self.owner.borrow().clone();
        if let Some(owner) = existing.as_ref().filter(|owner| owner.serves(&config)) {
            owner.set_physics(config.physics);
            owner.set_snap(config.snap);
            return Rc::clone(owner);
        }
        let owner = ScrollOwner::new(config, Rc::clone(&self.env));
        let outgoing = self.owner.replace(Some(Rc::clone(&owner)));
        if let Some(outgoing) = outgoing {
            outgoing.retire_into(&owner);
        }
        // A command queued before any owner served the controller — an
        // `animate_to` before mount, or across a controller swap — already
        // fired its notify with nobody to service it, and nothing guarantees
        // another one.
        owner.service_pending_command();
        owner
    }

    fn retire_owner(&mut self) {
        let outgoing = self.owner.borrow_mut().take();
        if let Some(owner) = outgoing {
            owner.retire();
        }
    }

    /// The hold for presses in `arena`: the one built for it, or another when
    /// the scope hands out an arena that admits members elsewhere. The hold it
    /// replaces is cancelled, which settles the content its contact stopped.
    fn bind_hold(&mut self, arena: GestureArena) {
        if let Some((current, _)) = &self.hold
            && current.admits_like(&arena)
        {
            return;
        }
        let hold = self.hold_recognizer(arena.clone());
        if let Some((_, outgoing)) = self.hold.replace((arena, hold)) {
            let _ = outgoing.cancel();
        }
    }

    /// The hold a press on this scrollable joins with while it moves
    /// (ADR-0208 rule 4): the press stops the motion, starts its contact
    /// sequence, and never becomes a tap of the content under it. When the
    /// hold ends without this scrollable's own drag taking over, the
    /// position settles through its physics from rest, so a pager stopped
    /// between pages still lands on one.
    fn hold_recognizer(&self, arena: GestureArena) -> Rc<HoldGestureRecognizer> {
        let fling = self.fling_controller.controller().clone();
        let wheel_motion = Rc::clone(&self.wheel_motion);
        let held = Rc::clone(&self.owner);
        let released = Rc::clone(&self.owner);
        let pipeline = self.pipeline.clone();
        HoldGestureRecognizer::builder(arena)
            .on_hold(move |details| {
                wheel_motion.borrow_mut().take();
                let owner = held.borrow().clone();
                match owner {
                    Some(owner) => owner.hold(details.sequence, details.kind),
                    None => {
                        let _ = fling.stop();
                    }
                }
            })
            .on_release(move |end| {
                let owner = released.borrow().clone();
                if let Some(owner) = owner {
                    owner.hold_ended(end, presentation_device_pixel_ratio(pipeline.as_ref()));
                }
            })
            .build()
    }

    /// Installs the binding's post-frame capability on the scroll
    /// controller's shared `ScrollPosition`, so the content extents a viewport's
    /// layout commits (`apply_viewport_dimension`/
    /// `apply_content_dimensions`) can flush a coalesced notification after
    /// layout instead of never notifying at all.
    ///
    /// Lifecycle-only (ADR-0021): called from
    /// `init_state`/`did_change_dependencies`, never from `build`. A no-op
    /// when no handle is available yet — `set_flush_handle` is idempotent, so
    /// a later call (e.g. from `did_change_dependencies`) still installs it.
    fn install_flush_handle(&self, ctx: &dyn LifecycleContext) {
        if let Some(handle) = ctx.post_frame_handle() {
            self.scroll_controller.position().set_flush_handle(handle);
        }
    }

    /// Installs the hooks `jump_to` calls on [`ScrollController`]: the
    /// synchronous cancellation (ADR-0037), closing over this state's own
    /// fling controller — see `ScrollController`'s `hooks` field docs for why
    /// `jump_to` needs one called AT jump_to time rather than a merely-queued
    /// command serviced on the next rebuild — and the jump through the
    /// owner's chain.
    ///
    /// Idempotent (mirrors `install_flush_handle`): called from `init_state`
    /// AND `did_update_view` (a controller swap must move the hooks onto the
    /// NEW controller — see `scroll_controller`'s field doc), always against
    /// whatever `self.scroll_controller` currently is.
    fn install_hooks(&mut self) {
        let fling = self.fling_controller.controller().clone();
        // A jump is a programmatic step through the owner's chain, and
        // waits while a pass of that chain runs.
        let [jump_owner, pass_owner, heading_owner, screen_owner] =
            std::array::from_fn(|_| Rc::clone(&self.owner));
        let hooks = Rc::new(ScrollableHooks {
            stop: Box::new(move || {
                let _ = fling.stop();
            }),
            jump: Box::new(move |target| {
                let owner = jump_owner.borrow().clone();
                owner.is_some_and(|owner| owner.jump(target))
            }),
            heading: Box::new(move || heading_owner.borrow().as_ref()?.heading()),
            on_screen: Box::new(move || {
                let owner = screen_owner.borrow().clone();
                owner.map(|owner| owner.offset_on_screen())
            }),
            build_phase: self.build_phase.clone(),
            wheel: Rc::clone(&self.wheel_port),
            in_pass: Box::new(move || {
                pass_owner
                    .borrow()
                    .as_ref()
                    .is_some_and(|owner| owner.in_pass())
            }),
        });
        self.scroll_controller.attach_hooks(Rc::clone(&hooks));
        self.hooks = Some(hooks);
    }

    fn detach_hooks(&mut self) {
        if let Some(hooks) = self.hooks.take()
            && self.scroll_controller.detach_hooks(&hooks)
        {
            self.scroll_controller.retire_pending_command();
        }
    }

    /// Installs (or re-installs) the fling value listener that pushes the
    /// ballistic simulation's current pixel position into
    /// `self.scroll_controller` each tick.
    ///
    /// Idempotent, mirroring `install_hooks`: called from `init_state`
    /// AND `did_update_view`, always against whatever `self.scroll_controller`
    /// currently is. Removes any previously-installed listener first — this
    /// is what closes the swap-blindness bug: without it, a controller SWAP
    /// left the listener captured in `init_state` pushing ticks into the OLD
    /// controller forever, so an `animate_to`/fling on the NEW controller
    /// drove `fling_controller`'s value but the new controller's own
    /// `pixels()` never moved.
    fn install_fling_listener(&mut self) {
        drop(self.fling_listener_id.take());
        let owner = Rc::clone(&self.owner);
        let listener_id = self
            .fling_controller
            .controller()
            .listen(std::rc::Rc::new(move || {
                // Each tick is a step of the sequence the run belongs to.
                let owner = owner.borrow().clone();
                if let Some(owner) = owner {
                    owner.tick();
                }
            }));
        self.fling_listener_id = Some(listener_id);
    }

    /// Installs the listener that services an `animate_to`/`jump_to`-queued
    /// command when the controller notifies (ADR-0037's "notify path").
    ///
    /// This used to happen inside the `build` closure of an `AnimatedBuilder`
    /// wrapping the whole viewport, which meant every scroll pixel rebuilt
    /// the viewport and every sliver view underneath it. Servicing the queue
    /// is the one thing that genuinely needed the notify, so it moved here
    /// and the rebuild went away.
    ///
    /// Re-entrancy: the notifier snapshots its listener list and wraps each
    /// callback, so a command that writes back through the same controller
    /// cannot disturb the notify in flight.
    fn install_command_listener(&mut self) {
        self.remove_command_listener();
        let scroll_ref = self.scroll_controller.clone();
        let owner = Rc::clone(&self.owner);
        let position = self.scroll_controller.position();
        let listener_id = position.listen_at_frames(Rc::new(move || {
            service_pending_command(&owner, &scroll_ref);
        }));
        self.command_listener = Some(listener_id);
        // Drain once on install. A command queued before this listener existed
        // — `animate_to` on a controller that is not attached to a mounted
        // `Scrollable` yet, or one handed over by a rebuild — already fired
        // its notify with nobody listening, and nothing guarantees a second
        // one: if the first layout's dimensions match what the controller
        // already held, it notifies nothing at all and the command waits
        // forever. The `AnimatedBuilder` this replaced serviced the queue on
        // its initial build, which covered the same case implicitly.
        service_pending_command(&self.owner, &self.scroll_controller);
    }

    /// Detach the command listener from whichever listenable it was installed
    /// on. Idempotent.
    fn remove_command_listener(&mut self) {
        drop(self.command_listener.take());
    }

    /// Installs the status listener that ends the position's scroll
    /// activity when the ballistic run settles or is stopped by a grab or
    /// teardown (`ForwardSettled` or `ReverseSettled`). The activity signal is what a
    /// floating header's snap trigger listens to — without this half, a
    /// fling would leave `is_scrolling` stuck true forever.
    fn install_fling_status_listener(&mut self) {
        drop(self.fling_status_subscription.take());
        let controller = self.scroll_controller.clone();
        let subscription = self
            .fling_controller
            .controller()
            .listen_status(std::rc::Rc::new(move |status| {
                if matches!(
                    status,
                    AnimationStatus::ForwardSettled | AnimationStatus::ReverseSettled
                ) {
                    controller.writer().set_is_scrolling(false);
                }
            }));
        self.fling_status_subscription = Some(subscription);
    }
}

impl ViewState<Scrollable> for ScrollableState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.pipeline = ctx.pipeline_owner().map(|cell| cell.downgrade());
        self.install_flush_handle(ctx);
        self.build_phase = ctx.build_phase();
        self.install_hooks();
        self.install_fling_listener();
        self.install_fling_status_listener();
        self.install_command_listener();

        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        *self.env.post_frame.borrow_mut() = ctx.post_frame_handle();
        self.pipeline = ctx.pipeline_owner().map(|cell| cell.downgrade());
        self.env.plane.set_pipeline(self.pipeline.clone());
        self.install_flush_handle(ctx);
        self.bind_animation_registry(ctx);
        let arena = GestureArenaScope::of(ctx);
        self.env.sequences.bind(arena.clone());
        *self.env.settings.borrow_mut() = GestureArenaScope::settings_or_default_of(ctx);
        self.bind_hold(arena);
    }

    fn apply_view(&mut self, view: &Scrollable, ctx: &dyn BuildContext) {
        // What the view leaves open, the behavior answers.
        let behavior = ScrollConfiguration::maybe_of(ctx);
        let details = ScrollBehaviorDetails::new(
            flui_view::environment::PlatformConvention::of(ctx),
            view.config.scroll_direction,
        );
        let asked: &dyn ScrollBehavior = behavior.as_deref().unwrap_or(&DefaultScrollBehavior);
        let devices = view
            .config
            .devices
            .unwrap_or_else(|| asked.drag_devices(&details));
        let physics = match &view.config.physics {
            Some(physics) => Rc::clone(physics),
            None => match &self.behavior_physics {
                Some(answer) if answer.answers(behavior.as_ref(), details) => {
                    Rc::clone(&answer.physics)
                }
                _ => {
                    let physics = asked.physics(&details);
                    let replaced = self.behavior_physics.replace(BehaviorAnswer {
                        behavior: behavior.clone(),
                        details,
                        physics: Rc::clone(&physics),
                    });
                    // A user physics' destructor runs with nothing borrowed.
                    drop(replaced);
                    physics
                }
            },
        };
        // No explicit override: resolve the way the standard scroll views
        // resolve their viewport's `AxisDirection` — same helper, same
        // ambient `Directionality`, same axis and `reverse` — so the two
        // agree without `Scrollable` seeing what the viewport computed. See
        // `axis_direction`'s field docs for the override case.
        let axis_direction = view.axis_direction.unwrap_or_else(|| {
            axis_direction_from_axis_reverse_and_directionality(
                ctx,
                view.config.scroll_direction,
                view.config.reverse,
            )
        });
        let owner = self.owner(view, &physics, axis_direction, ctx);
        let motion = view.anchored.as_ref().map(|leaf| {
            *leaf.slot.owner.borrow_mut() = Rc::downgrade(&owner);
            Rc::clone(&leaf.motion)
        });
        // The hook a user callback may replace runs after this borrow ends.
        let outgoing = self.env.motion.replace(motion);
        drop(outgoing);
        // An anchored drag and a control publish their own node and are no
        // reveal scope: the first is no view onto content of its own, and a
        // control reveals what it shows itself (`ScrollReveal::of_control`).
        let move_to = if view.anchored.is_some() || view.part_of_control {
            self.reveal.configure(None, ctx);
            None
        } else {
            let move_to = semantic_scroll_mover(Rc::clone(&owner), self.pipeline.clone());
            self.reveal.configure(
                Some(RevealMove {
                    move_to: Rc::clone(&move_to),
                    controller: self.scroll_controller.clone(),
                    pipeline: self.pipeline.clone(),
                    axis: view.config.scroll_direction,
                    reversed: axis_direction.is_reversed(),
                }),
                ctx,
            );
            Some(move_to)
        };
        let position_label = WidgetsMessages::SCROLL_POSITION.resolve(ctx);
        // The observer above hears of this scroll view only when no other
        // sits between them; an anchored drag is no scroll view.
        if view.anchored.is_some() {
            self.observed_by.clear();
        } else {
            self.observed_by.sync(
                ctx,
                &ObservedScroll {
                    controller: self.scroll_controller.clone(),
                    axis_direction,
                },
            );
        }
        self.applied_configuration = Some(AppliedConfiguration {
            devices,
            axis_direction,
            owner,
            move_to,
            position_label,
            behavior,
            platform: details.platform(),
        });
    }

    fn build(&self, view: &Scrollable, ctx: &dyn BuildContext) -> impl IntoView {
        let applied_configuration = self
            .applied_configuration
            .clone()
            .expect("BUG: `apply_view` runs before every build");
        let anchored = view.anchored.is_some();
        let devices = applied_configuration.devices;
        let fling_controller = self.fling_controller.controller().clone();

        // The viewport re-lays itself out from the render side: it
        // subscribes to the offset and marks needs-layout
        // (`crates/flui-objects/src/sliver/viewport/subscribed_offset.rs`). So this build runs
        // when the *configuration* changes, never per scroll pixel: the
        // `AnimatedBuilder` that used to wrap it rebuilt the viewport and
        // every sliver view underneath on every offset write. What genuinely
        // needed the notify — servicing an `animate_to`/`jump_to` command —
        // is a listener now (`install_command_listener`).
        let gestures = self
            .drag_gestures(view, &applied_configuration, self.viewport_content(view))
            .boxed();
        // The behavior's bar, unless a bar above already follows this
        // scroll view. Inside the listener, so a wheel over the bar still
        // reaches what encloses the scroll view once the bar cannot move.
        let gestures = if anchored || self.observed_by.under_scrollbar() {
            gestures
        } else {
            let asked: &dyn ScrollBehavior = applied_configuration
                .behavior
                .as_deref()
                .unwrap_or(&DefaultScrollBehavior);
            asked.build_scrollbar(
                ctx,
                gestures,
                &ScrollableDetails::new(
                    applied_configuration.platform,
                    applied_configuration.axis_direction,
                    self.scroll_controller.clone(),
                ),
            )
        };
        // A touchpad pan contests the contact with the recognizers that feed
        // on it along this axis, while there is anywhere to scroll
        // (ADR-0251). An anchored drag is moved by its own drag.
        let listener = Listener::new();
        let listener = if anchored {
            listener
        } else {
            let pan_position = self.scroll_controller.position();
            listener.scroll_axis(view.config.scroll_direction, move || {
                can_move(&pan_position)
            })
        };
        // One handler for the content and for a bar over it, so a tick moves
        // the same distance through the same nested chain over either.
        let wheel: WheelHandler = Rc::new(self.wheel_claim(
            view,
            &applied_configuration,
            GestureArenaScope::wheel_preferences_of(ctx),
        ));
        self.wheel_port.set(Some(Rc::clone(&wheel)));
        let listener = listener
            .on_scroll_claim(move |event| wheel(event))
            .on_pointer_signal(self.touchpad_hold(&applied_configuration))
            .child(if anchored {
                // An anchored drag is no drop autoscroll target.
                gestures
            } else {
                DragAutoscrollAnchor::new(Rc::clone(&self.autoscroll), Child::some(gestures))
                    .boxed()
            });
        // A press joins as a hold only while motion it catches moves the
        // scrollable, or is about to settle it: a wheel's easing goes on under a click, which
        // reaches the content.
        let listener = match &self.hold {
            Some((_, hold)) => {
                let (moving, catching) =
                    (fling_controller, Rc::clone(&applied_configuration.owner));
                listener.recognizer_when(hold, move |dispatch| {
                    (moving.is_animating() && catching.catchable() || catching.awaits_settle())
                        && match dispatch.local {
                            PointerEvent::Down(down) => {
                                devices == PointerKindSet::all()
                                    || devices.contains_kind(down.pointer.kind)
                            }
                            _ => true,
                        }
                })
            }
            None => listener,
        };
        // The scrollable's own plane: its deltas and its pointer are
        // local to this box.
        let listener = AnchoredBox::new(self.env.plane.anchor(), listener);
        let content = self.semantic_content(view, &applied_configuration, listener.boxed());
        let scope = NestedScrollScope::new(Rc::clone(applied_configuration.owner.node()), content);
        Focus::new(scope)
            .focus_node(Rc::clone(&self.focus))
            .autofocus(view.config.autofocus)
            .can_request_focus(view.takes_the_focus())
            // No stop of traversal, but for a control such as a wheel, whose
            // position publishes its focus. No semantics of its own: an
            // anchored drag's stop is the row of its gesture
            // alternatives, around it.
            .skip_traversal(!view.config.is_tab_stop)
            .include_semantics(false)
            .on_key_event(self.key_handler(view, &applied_configuration))
    }

    fn did_update_view(&mut self, old_view: &Scrollable, new_view: &Scrollable) {
        // Without a controller of its own, a rebuild keeps the position this
        // state made; one taken away from the application gets a fresh one.
        let incoming = match (&new_view.config.controller, &old_view.config.controller) {
            (Some(controller), _) => controller.clone(),
            (None, None) => return,
            (None, Some(_)) => ScrollController::new(),
        };
        if self
            .scroll_controller
            .position()
            .ptr_eq(&incoming.position())
        {
            return;
        }
        // Stop the retired trajectory while its listeners still target the
        // old position; its metrics must never drive the incoming position.
        self.retire_owner();
        self.wheel_motion.borrow_mut().take();
        let _ = self.fling_controller.controller().stop();
        self.scroll_controller.writer().set_is_scrolling(false);
        self.remove_command_listener();
        self.detach_hooks();
        self.scroll_controller = incoming;
        // The incoming position reports the extents its first layout gives
        // it, as the one this state was mounted with does.
        let post_frame = self.env.post_frame.borrow().clone();
        if let Some(handle) = post_frame {
            self.scroll_controller.position().set_flush_handle(handle);
        }
        self.recognizer_owner = Rc::new(());
        self.install_fling_listener();
        self.install_fling_status_listener();
        self.install_command_listener();
        self.install_hooks();
    }

    fn dispose(&mut self) {
        // The steps below run listeners of the position and of the observers
        // above (a scroll listener's callback among them), and any may panic:
        // each runs under one containment, the rest of the disposal still
        // runs, and the first panic leaves after it.
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.observed_by.clear());
        self.wheel_port.set(None);
        first.contain(|| self.retire_owner());
        self.reveal.motion.borrow_mut().take();
        self.reveal.parent.borrow_mut().take();
        self.wheel_motion.borrow_mut().take();
        // An unmount mid-drag or mid-ballistic-run must not leave the shared
        // position claiming a scroll is underway — end the activity FIRST,
        // while this state still knows which position it was driving (the
        // status listener below is about to be detached and could never
        // deliver the settle).
        first.contain(|| self.scroll_controller.writer().set_is_scrolling(false));
        // Remove the value listener before disposing the controller so the
        // listener closure cannot fire after the state is gone.
        drop(self.fling_listener_id.take());
        drop(self.fling_status_subscription.take());
        self.remove_command_listener();
        drop(self.pace_subscription.take());
        // Release the registration so the binding does not hold a
        // reference to the disposed controller.
        // Detach the ADR-0037 stop hook and drop any not-yet-serviced
        // pending command — without this, the user-held `ScrollController`
        // would keep an `Arc` closing over this about-to-be-disposed
        // `fling_controller` alive (and reachable via `jump_to`) forever, and
        // a command queued while still attached to THIS widget would
        // otherwise resurface against a DIFFERENT `ScrollableState` if the
        // same controller is later re-attached to a new `Scrollable`.
        self.detach_hooks();
        first.contain(|| self.fling_controller.dispose());
        first.resume();
    }
}

/// The pieces `ScrollableState::build` composes.
impl ScrollableState {
    /// What scrolls: the anchored drag's content, or the caller's viewport
    /// under a scope that publishes this position.
    ///
    /// The composed viewport's offset IS this controller's shared
    /// `ScrollPosition`, so a gesture write is observed directly (no push
    /// from this rebuild) and the content extents the viewport's layout
    /// commits flush back into the same position: see
    /// `ScrollPosition`'s docs and `Viewport::new`.
    fn viewport_content(&self, view: &Scrollable) -> BoxedView {
        let scroll_controller = &self.scroll_controller;
        let content = (view.viewport)(scroll_controller.position());
        if view.anchored.is_some() {
            // An anchored drag's content is no scroll view: nothing
            // inside it scrolls with this position.
            return content;
        }
        // The scope re-publishes the position to the built subtree, so
        // content INSIDE the scrolled slivers (a floating header's snap
        // trigger, a scrollbar) can subscribe to the position the gestures
        // actually drive, and a focusable list inside can ask this
        // controller to jump.
        ScrollPositionScope::new(scroll_controller, content).boxed()
    }

    /// The drag over `content`: grab, update, release and cancel, each
    /// through the owner.
    fn drag_gestures(
        &self,
        view: &Scrollable,
        applied_configuration: &AppliedConfiguration,
        content: BoxedView,
    ) -> GestureDetector {
        let scroll_direction = view.config.scroll_direction;
        let anchored = view.anchored.is_some();
        let admission = view
            .anchored
            .as_ref()
            .and_then(|leaf| leaf.admission.clone());
        let admission = admission.or_else(|| {
            view.steps_aside_when_it_fits.then(|| {
                let position = self.scroll_controller.position();
                ContactAdmission::new(move |_| can_move(&position))
            })
        });
        let cancelled = view
            .anchored
            .as_ref()
            .and_then(|leaf| leaf.cancelled.clone());
        let devices = applied_configuration.devices;
        // Clones for the gesture callbacks; each closure needs its own
        // `Arc`-counted handle (no refcount bump at call time).
        let fling_stop = self.fling_controller.controller().clone();
        let wheel_drag = Rc::clone(&self.wheel_motion);
        let owner_start = Rc::clone(&applied_configuration.owner);
        let focus_pan = view.takes_the_focus().then(|| Rc::clone(&self.focus));
        let owner_update = Rc::clone(&applied_configuration.owner);
        let owner_end = Rc::clone(&applied_configuration.owner);
        let owner_lost = Rc::clone(&applied_configuration.owner);
        let pipeline_fling = self.pipeline.clone();

        // Scrollable uses HitTestBehavior::Opaque so the
        // gesture area fires regardless of whether the child content is
        // itself hittable (e.g. an empty SizedBox).
        let mut gestures = GestureDetector::new().told_gestures(view.told_gestures);
        if let Some(admission) = admission {
            gestures = gestures.admission(admission);
        }
        gestures
            .recognizer_owner(Rc::clone(&self.recognizer_owner))
            // An anchored drag is hit where its moved child is painted,
            // which its content makes opaque; a scroll view over its
            // whole box.
            .behavior(if anchored {
                HitTestBehavior::DeferToChild
            } else {
                HitTestBehavior::Opaque
            })
            // The drag claims a contact only past its own axis's slop, so
            // a scrollable inside one on the other axis shares the
            // contact's motion by axis.
            .drag(
                match scroll_direction {
                    Axis::Vertical => DragSlot::vertical(),
                    Axis::Horizontal => DragSlot::horizontal(),
                }
                .pointer_strategy(
                    flui_interaction::gesture::DragPointerStrategy::ContinueWithRemaining,
                )
                // The contact a touchpad pan opens is the scroll target's to
                // contest, not a drag of its own beside it (ADR-0251 §2).
                .allowed_devices({
                    let mut own = devices;
                    own.remove(PointerKindSet::TRACKPAD);
                    own
                })
                .on_start(move |_ctx, details| {
                    wheel_drag.borrow_mut().take();
                    // A drag on a scrollable gives it the keys.
                    if let Some(focus) = &focus_pan {
                        let _ = focus.request_focus();
                    }
                    // The contact's sequence: the one a press on the moving
                    // scrollable already began, or a new one that preempts
                    // whatever motion the scrollable drives.
                    owner_start.begin_contact(details.sequence, details.kind, details.device);
                    // Grab: halt any in-flight run so the list stops at the
                    // finger's contact position.
                    let _ = fling_stop.stop();
                    // AFTER the stop: stopping fires the status listener,
                    // which marks the position idle — the grab that begins a
                    // new drag must win that ordering, or a fling-into-drag
                    // hand-off would flicker the activity signal off.
                    owner_start.begin_drag_activity();
                })
                .on_update(move |_ctx, details| {
                    let finger = match scroll_direction {
                        Axis::Vertical => details.delta.dy,
                        Axis::Horizontal => details.delta.dx,
                    };
                    if finger == 0.0 {
                        return;
                    }
                    owner_update.drag(
                        owner_update.finger_to_physical(finger),
                        Point::new(details.local_position.dx, details.local_position.dy),
                    );
                })
                .on_end(move |_ctx, details| {
                    // Pointer velocity is in "screen coordinates": positive
                    // dy/dx = finger moving down/right; the content follows the
                    // finger, so the offset moves against it.
                    let completed =
                        details.reason != flui_interaction::gesture::GestureEndReason::Cancelled;
                    let finger = if completed {
                        match scroll_direction {
                            Axis::Vertical => details.fling_velocity().pixels_per_second.dy,
                            Axis::Horizontal => details.fling_velocity().pixels_per_second.dx,
                        }
                    } else {
                        0.0
                    };
                    // With no run after it, the release ends the scrolling.
                    owner_end.drag_ended(
                        completed,
                        owner_end.finger_to_physical(finger),
                        presentation_device_pixel_ratio(pipeline_fling.as_ref()),
                    );
                    // After the drag's own settle: an anchored drag's host may
                    // replace it with a return.
                    if !completed && let Some(cancelled) = &cancelled {
                        cancelled();
                    }
                })
                .on_cancel(move |_ctx| owner_lost.drag_lost()),
            )
            .child(content)
    }

    /// Fingers that come to rest on a touchpad catch the motion this
    /// scrollable drives, as a press does (ADR-0208 rule 4): the fling stops
    /// and the position settles through its physics from rest. A notched
    /// wheel's easing goes on, as it does under a click, and a wheel that waits
    /// to settle is left to: fingers that report their rest report their lift
    /// too, and the settle waits for that.
    #[track_caller]
    fn touchpad_hold(
        &self,
        applied_configuration: &AppliedConfiguration,
    ) -> impl Fn(&mut EventContext<'_>, PointerDispatch<'_>) + use<> {
        let moving = self.fling_controller.controller().clone();
        let owner = Rc::clone(&applied_configuration.owner);
        let pipeline = self.pipeline.clone();
        move |_ctx, dispatch| {
            let PointerEvent::TouchpadHold(hold) = dispatch.local else {
                return;
            };
            if hold.phase != TouchpadHoldPhase::Begin
                || !(moving.is_animating() && owner.catchable())
            {
                return;
            }
            owner.hold(None, hold.pointer().kind);
            owner.hold_ended(
                HoldEnd::Lifted,
                presentation_device_pixel_ratio(pipeline.as_ref()),
            );
        }
    }

    /// The wheel / trackpad claim.
    ///
    /// Wheel / trackpad scrolling has no drag semantics: no slop or
    /// arena hold-and-release. Known notches animate; precise and
    /// unknown packets apply immediately. Every accepted destination
    /// accumulates independently of the displayed intermediate pixels.
    /// The tick
    /// clamps HARD to the extents (a wheel never overscrolls), pulses the
    /// scroll activity with the USER direction around the pixel write, and
    /// ends the pulse after the frame that consumes it.
    ///
    /// The claim channel makes nested scrollables arbitrate instead
    /// of both scrolling: `Continue` when the tick cannot move this
    /// position (zero delta, or already clamped at the extent) means
    /// "only express interest in the event if it would actually result
    /// in a scroll" — the outer scrollable then takes the tick.
    fn wheel_claim(
        &self,
        view: &Scrollable,
        applied_configuration: &AppliedConfiguration,
        wheel_preferences: WheelPreferencesProvider,
    ) -> impl Fn(&ScrollEvent) -> EventPropagation + use<> {
        let wheel_distances = view.config.wheel_distances;
        let scroll_direction = view.config.scroll_direction;
        let anchored = view.anchored.is_some();
        let axis_direction = applied_configuration.axis_direction;
        let ctrl_wheel = self.scroll_controller.clone();
        let fling_wheel = self.fling_controller.controller().clone();
        let wheel_motion = Rc::clone(&self.wheel_motion);
        let carried = Rc::clone(&self.carried_detents);
        let owner_wheel = Rc::clone(&applied_configuration.owner);
        move |data: &ScrollEvent| {
            // None once a snap policy failed to say: the leaf keeps what it owes.
            let mut rest = Some(WheelRest::WhereItIs);
            let mut failure = FirstPanic::new();
            if !anchored {
                let _ = owner_wheel.catch_up(&mut failure);
            }
            let handled = failure.contain(|| {
                // A wheel does not drag to an anchor: it scrolls what
                // encloses the anchored drag.
                if anchored {
                    return EventPropagation::Continue;
                }
                // Platform deltas arrive already normalized:
                // positive = content scrolls down (each backend converts its native axes
                // and units at its own boundary). Only the reversed-axis
                // flip the drag arms use applies here.
                let forward = if axis_direction.is_reversed() {
                    -1.0
                } else {
                    1.0
                };
                // Deliberately modifier-agnostic: a ctrl+wheel tick over a
                // plain list scrolls like any other. The ctrl+wheel-zooms contract needs no
                // decline here: a chord-gated zoom consumer sits INSIDE
                // the scrollable, and the leaf-first claim walk asks it
                // first.
                let distance = forward
                    * wheel_axis_delta(
                        scroll_direction,
                        data,
                        ctrl_wheel.position().viewport_dimension(),
                        &wheel_preferences.snapshot(),
                        wheel_distances,
                    );
                let position = ctrl_wheel.position();
                let pixels = ctrl_wheel.pixels();
                let accepted = wheel_motion.borrow().clone();
                let live = accepted.filter(|motion| {
                    motion.generation.get().is_none_or(|generation| {
                        generation == fling_wheel.run_generation()
                            && fling_wheel.status().is_directional()
                    })
                });
                // The run knows its destination in the viewport as it is now.
                let heading = live.map(|motion| owner_wheel.heading().unwrap_or(motion.target));
                // The target the wheel stands on or goes to, where the snap
                // policy counts in them.
                rest = None;
                let item = owner_wheel.step_from(heading.unwrap_or(pixels), 0);
                rest = Some(match item {
                    ItemStep::To(_) if data.phase.is_none() => WheelRest::WhenQuiet,
                    ItemStep::To(_) => WheelRest::AtLatchEnd,
                    ItemStep::Distance => WheelRest::WhereItIs,
                    // The policy cannot say where the wheel stands.
                    ItemStep::Refused => return EventPropagation::Continue,
                });
                let pointer = data.position.get();
                let pointer = Point::new(pointer.x, pointer.y);
                let device = ScrollDevice::Pointer {
                    kind: data.pointer.kind,
                    device: data.pointer.device,
                };
                let cause = match data.phase {
                    Some(
                        ScrollPhase::MomentumBegan
                        | ScrollPhase::MomentumChanged
                        | ScrollPhase::MomentumEnded,
                    ) => ScrollCause::Momentum,
                    _ => ScrollCause::UserInput,
                };
                // At its extent the leaf still carries the packet to
                // a participant above it (a collapsing header), which
                // has no claim of its own.
                let at_extent = || {
                    if distance != 0.0
                        && owner_wheel.wheel_at_extent(device, cause, distance, pointer)
                    {
                        EventPropagation::Stop
                    } else {
                        EventPropagation::Continue
                    }
                };
                let steps = match item {
                    ItemStep::Distance => None,
                    _ => wheel_steps(data, forward * wheel_axis_part(scroll_direction, data)),
                };
                let (target, delta, eased) = if let Some(detents) = steps {
                    let ItemStep::To(item) = item else {
                        return EventPropagation::Continue;
                    };
                    if detents == 0.0 {
                        return EventPropagation::Continue;
                    }
                    // Asked before anything is counted: at the end of the
                    // range a packet is the enclosing scrollable's.
                    let ItemStep::To(next) =
                        owner_wheel.step_from(item, if detents > 0.0 { 1 } else { -1 })
                    else {
                        return EventPropagation::Continue;
                    };
                    if next == item {
                        carried.clear();
                        return at_extent();
                    }
                    let source = WheelSource {
                        device,
                        latch: owner_wheel.dispatched_sequence(),
                    };
                    let target = match carried.add(source, item, detents) {
                        0 => {
                            // A part of a detent is the wheel's all the same:
                            // it stops what moves it, but a notch's run.
                            if heading.is_none()
                                && let Some(sequence) = owner_wheel.wheel_sequence(device)
                            {
                                sequence.aim(pointer);
                                owner_wheel.halt(&sequence);
                                let _ = fling_wheel.stop();
                            }
                            return EventPropagation::Stop;
                        }
                        1 | -1 => next,
                        steps => match owner_wheel.step_from(item, steps) {
                            ItemStep::To(target) => target,
                            _ => return EventPropagation::Continue,
                        },
                    };
                    carried.moved_to(target);
                    (target, target - item, true)
                } else {
                    if distance == 0.0 || !distance.is_finite() {
                        return EventPropagation::Continue;
                    }
                    let eased =
                        item == ItemStep::Distance && data.precision == ScrollPrecision::Notched;
                    let base = heading.filter(|_| eased).unwrap_or(pixels);
                    let proposed = base + distance;
                    if !proposed.is_finite() {
                        return EventPropagation::Continue;
                    }
                    let target =
                        proposed.clamp(position.min_scroll_extent(), position.max_scroll_extent());
                    if target == base {
                        return at_extent();
                    }
                    (target, distance, eased)
                };
                tracing::trace!(delta, target, pixels, "pointer-scroll tick");
                // Commit admission before callbacks. A nested tick inherits
                // this destination and replaces its owner; the older handler
                // then stops without overwriting the newer accepted work.
                let motion = Rc::new(WheelMotion {
                    target,
                    generation: Cell::new(None),
                });
                *wheel_motion.borrow_mut() = Some(Rc::clone(&motion));
                let is_current = || {
                    wheel_motion
                        .borrow()
                        .as_ref()
                        .is_some_and(|current| Rc::ptr_eq(current, &motion))
                };
                // The packet is a step of the binding's latch for this
                // source; a new latch preempts the motion of the last one.
                let Some(sequence) = owner_wheel.wheel_sequence(device) else {
                    wheel_motion.borrow_mut().take();
                    return EventPropagation::Continue;
                };
                sequence.aim(pointer);
                if !is_current() {
                    return EventPropagation::Stop;
                }
                // A wheel tick interrupts whatever animation is driving
                // the position — otherwise the controller's run would
                // overwrite the wheel write on its next tick (the same
                // cancel the drag-grab and `jump_to` paths do).
                owner_wheel.halt(&sequence);
                let _ = fling_wheel.stop();
                if !is_current() {
                    return EventPropagation::Stop;
                }
                if eased {
                    // Start at the displayed position, never at the previous
                    // destination or a stale programmatic animation value.
                    let _ = fling_wheel.set_value(pixels);
                    if !is_current() {
                        return EventPropagation::Stop;
                    }
                    let started =
                        owner_wheel.animate_wheel(&sequence, target, Duration::from_millis(150));
                    if is_current() {
                        if started {
                            motion.generation.set(Some(fling_wheel.run_generation()));
                            owner_wheel.wheel_activity(delta);
                        } else {
                            wheel_motion.borrow_mut().take();
                        }
                    }
                    return EventPropagation::Stop;
                }
                // The wheel pulse: scrolling, in the packet's direction.
                owner_wheel.wheel_activity(delta);
                if !is_current() {
                    return EventPropagation::Stop;
                }
                owner_wheel.wheel_step(&sequence, cause, target);
                if !is_current() {
                    return EventPropagation::Stop;
                }
                wheel_motion.borrow_mut().take();
                owner_wheel.end_wheel_pulse();
                EventPropagation::Stop
            });
            // A packet that failed on the way retires what it accepted: the
            // next notch counts from what is shown.
            if handled.is_none() {
                let accepted = wheel_motion.borrow().clone();
                if accepted.is_some_and(|motion| motion.generation.get().is_none()) {
                    wheel_motion.borrow_mut().take();
                }
                let _ = failure.contain(|| owner_wheel.end_wheel_pulse());
            }
            // Asked now, while the packet is handled: a press asks only
            // whether a settle is owed.
            if rest.is_some_and(|rest| rest != WheelRest::WhereItIs)
                && failure.contain(|| owner_wheel.stands_on_item()) == Some(true)
            {
                rest = Some(WheelRest::WhereItIs);
            }
            // Moved or not, the packet tells the sequence this leaf
            // leads for its latch where the latch ends.
            let _ = failure.contain(|| owner_wheel.wheel_latch(rest));
            failure.resume();
            handled.unwrap_or(EventPropagation::Stop)
        }
    }

    /// The viewport and position semantics around `listener`, in the focus
    /// reveal scope; an anchored drag publishes its own adjustable node and
    /// is no reveal scope, since it is not a view onto its content.
    fn semantic_content(
        &self,
        view: &Scrollable,
        applied_configuration: &AppliedConfiguration,
        listener: BoxedView,
    ) -> BoxedView {
        let Some(move_to) = applied_configuration.move_to.clone() else {
            return listener;
        };
        let (viewport_semantics, position_semantics) = scroll_semantics(
            self.scroll_controller.clone(),
            self.pipeline.clone(),
            applied_configuration.axis_direction,
            move_to,
            &view.config,
            applied_configuration.position_label.clone(),
        );
        let aside = view.steps_aside_when_it_fits;
        let viewport_semantics = viewport_semantics.silent_while_it_fits(aside);
        let position_semantics = position_semantics.silent_while_it_fits(aside);
        let position = if view.config.is_tab_stop {
            PositionStop {
                semantics: position_semantics,
                content: listener,
            }
            .boxed()
        } else {
            position_semantics.child(listener).boxed()
        };
        let reveal: SharedRevealTarget = Rc::clone(&self.reveal) as SharedRevealTarget;
        FocusRevealScope::new(reveal, viewport_semantics.child(position)).boxed()
    }

    /// The keyboard handler of the scrollable's focus.
    #[track_caller]
    fn key_handler(
        &self,
        view: &Scrollable,
        applied_configuration: &AppliedConfiguration,
    ) -> impl Fn(&mut EventContext<'_>, &KeyEvent) -> KeyEventResult + use<> {
        let wheel_distances = view.config.wheel_distances;
        let scroll_direction = view.config.scroll_direction;
        let anchored = view.anchored.is_some();
        let leaves_keys = view.leaves_keys;
        let axis_direction = applied_configuration.axis_direction;
        let key_item_step = match scroll_direction {
            Axis::Vertical => wheel_distances.line,
            Axis::Horizontal => wheel_distances.character,
        };
        let key_snap = view.config.snap.clone();
        let key_items = view.config.items.clone();
        let key_owner = Rc::clone(&applied_configuration.owner);
        let key_pipeline = self.pipeline.clone();
        move |_ctx: &mut EventContext<'_>, event: &KeyEvent| {
            let pipeline = key_pipeline.as_ref();
            if leaves_keys {
                return KeyEventResult::Ignored;
            }
            if event.state == KeyState::Up {
                key_owner.key_released(event.code);
                return KeyEventResult::Ignored;
            }
            if event.composition == ImeComposition::Active {
                return KeyEventResult::Ignored;
            }
            FirstPanic::scope(|failure| {
                let _ = key_owner.catch_up(failure);
                let position = key_owner.controller().position();
                let target = if anchored {
                    anchored_key_target(
                        event,
                        scroll_direction,
                        axis_direction.is_reversed(),
                        &position,
                        key_snap.as_deref(),
                    )
                } else {
                    key_target(
                        event,
                        scroll_direction,
                        axis_direction.is_reversed(),
                        key_item_step,
                        &key_owner,
                        key_snap.as_deref(),
                        key_items.as_deref(),
                    )
                };
                let Some(target) = target else {
                    return KeyEventResult::Ignored;
                };
                let outcome = key_owner.key_scroll(
                    event.code,
                    event.state == KeyState::Down(KeyPress::AutoRepeat),
                    target,
                    presentation_device_pixel_ratio(pipeline),
                );
                match outcome {
                    MoveOutcome::Unmoved => KeyEventResult::Ignored,
                    MoveOutcome::Moved | MoveOutcome::Settling => KeyEventResult::Handled,
                }
            })
        }
    }
}

/// Fraction of the viewport one assistive-technology scroll step moves, so
/// the last line before the step stays on screen after it.
const A11Y_SCROLL_STEP: f64 = 0.8;

/// The release speed, logical px/s, a key stands for when it asks a snap
/// policy for the next target: a flick, faster than any policy's tolerance.
const SNAP_KEY_FLICK: f64 = 1000.0;

/// Where a semantics action takes a scroll view.
#[derive(Clone, Copy)]
enum SemanticTarget {
    /// This offset, or the end that it lies past.
    Offset(f64),
    /// This far on, or back where it is negative, for an element to show: at an end that still hides it there
    /// is nothing to do.
    Reveal(f64),
    /// This far on, or back where it is negative. A step too short to leave the target a snapping view
    /// stands on, or settles to, takes the next one, as a key does.
    /// Under a policy that counts in targets the distance is its sign and `unit`.
    Step { distance: f64, unit: StepUnit },
}

/// Moves the scroll view for a semantics action, and answers whether it did or stood there.
type SemanticMove = Rc<dyn Fn(SemanticTarget, ScrollCause) -> ActionOutcome>;

/// The one movement every semantic scroll goes through: an assistive scroll
/// action (`UserInput` from the assistive device) or a reveal
/// (`Programmatic`) dispatched through the owner's chain, clamped to the
/// extents, then settling through the physics as a release from rest would.
/// The owner ends the move's activity.
fn semantic_scroll_mover(
    owner: Rc<ScrollOwner>,
    pipeline: Option<WeakPipelineCell>,
) -> SemanticMove {
    Rc::new(move |target, cause| {
        FirstPanic::scope(|failure| {
            let _ = owner.catch_up(failure);
            let device_pixel_ratio = presentation_device_pixel_ratio(pipeline.as_ref());
            let target = match target {
                SemanticTarget::Offset(offset) if !offset.is_finite() => {
                    return ActionOutcome::NotPerformed;
                }
                SemanticTarget::Offset(offset) => {
                    let position = owner.controller().position();
                    offset.clamp(position.min_scroll_extent(), position.max_scroll_extent())
                }
                SemanticTarget::Reveal(distance) => owner.controller().pixels() + distance,
                SemanticTarget::Step { distance, unit } => {
                    let Some(target) = step_target(&owner, distance, unit, device_pixel_ratio)
                    else {
                        return ActionOutcome::NotPerformed;
                    };
                    target
                }
            };
            owner.move_to(target, cause, device_pixel_ratio)
        })
    })
}

/// What an assistive scroll of `unit` moves by under a policy that counts in targets.
fn counted_unit(unit: SemanticsScrollUnit) -> StepUnit {
    match unit {
        SemanticsScrollUnit::Item => StepUnit::Item,
        _ => StepUnit::Page,
    }
}

/// Where a step of `distance` takes the leaf of `owner`: to the next target of a snap policy that counts in them,
/// else as far as it says, or to the next target of a snap policy that would leave it on the one it stands on or
/// settles to. `None` where the policy has no target further on.
fn step_target(
    owner: &ScrollOwner,
    distance: f64,
    unit: StepUnit,
    device_pixel_ratio: DevicePixelRatio,
) -> Option<f64> {
    let pixels = owner.controller().pixels();
    let page = owner.controller().position().viewport_dimension() * A11Y_SCROLL_STEP;
    match owner.step_by(unit, distance > 0.0, page) {
        ItemStep::To(target) => {
            let stands = owner.rests() && (target - pixels).abs() < AT_TARGET;
            return (!stands).then_some(target);
        }
        ItemStep::Refused => return None,
        ItemStep::Distance => {}
    }
    let there = pixels + distance;
    let Some(snap) = owner.snap() else {
        return Some(there);
    };
    let rest = owner.comes_to_rest_at(device_pixel_ratio);
    let leaves = |to: f64| (to - rest) * distance.signum() > AT_TARGET;
    if leaves(owner.rests_at(there, device_pixel_ratio)) {
        return Some(there);
    }
    let metrics = ScrollMetrics::from(&owner.controller().position());
    let next = snap_target_beyond(rest, metrics, &*snap, distance > 0.0);
    Some(if leaves(next) { next } else { there })
}

/// How a scroll view moves to reveal: the semantic mover and the
/// orientation it moves in, from the current configuration.
#[derive(Clone)]
struct RevealMove {
    move_to: SemanticMove,
    controller: ScrollController,
    pipeline: Option<WeakPipelineCell>,
    axis: Axis,
    reversed: bool,
}

impl RevealMove {
    /// Scrolls by `distance` along the screen, and answers where `rect` is after it.
    fn moved_by(&self, distance: f64, rect: Rect<f64>) -> Rect<f64> {
        if distance == 0.0 || !distance.is_finite() {
            return rect;
        }
        let before = self.controller.pixels();
        let _ = (self.move_to)(
            SemanticTarget::Reveal(if self.reversed { -distance } else { distance }),
            ScrollCause::Programmatic,
        );
        // What actually moved, clamped to the extents: the content moved against the offset, or
        // with it when reversed.
        let moved = self.controller.pixels() - before;
        let shift = if self.reversed { moved } else { -moved };
        if !shift.is_finite() {
            return rect;
        }
        rect.translate(match self.axis {
            Axis::Vertical => Vec2::new(0.0, shift),
            Axis::Horizontal => Vec2::new(shift, 0.0),
        })
    }
}

/// Where an item of a list wheel is. The wheel is alone in its viewport, as its sliver asks.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlaceOnWheel {
    /// The scroll offset at which the item is at the centre.
    centred_at: f64,
    /// Whether the item stands inside the viewport from edge to edge, or at its centre, where the
    /// wheel comes to rest if it stops now. A rectangle a request brings may be older than the last
    /// move, and a wheel that stops goes on to its nearest item.
    shows: bool,
}

/// Where a render object is in the viewport of a scroll view.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlaceInViewport {
    /// How much of the viewport, in logical pixels, stays covered in front of the object by what
    /// is pinned before it.
    pub(super) obstruction: f64,
    /// Whether that is at the viewport's trailing edge: the object grows in reverse, from the
    /// center of the viewport.
    pub(super) is_reverse_half: bool,
    /// Where in the viewport the offset zero is, as a share of its length.
    pub(super) anchor: f64,
    /// Where a list wheel of this viewport centres the item that holds the object, and whether the
    /// item stands on the cylinder now.
    pub(super) on_wheel: Option<PlaceOnWheel>,
    /// Whether another viewport of slivers is between the object and this one.
    pub(super) is_in_inner_viewport: bool,
}

/// The place of `target` in the viewport scrolled by `position`, `None` when it is in none.
///
/// Walks from `target` up the render tree to the viewport whose offset is `position`, adding what
/// each container keeps covered before the child on the way ([`PipelineOwner::pinned_before`]). A
/// viewport inside that one starts the sum again: what it covers does not move with `position`.
///
/// The viewport of a `SingleChildScrollView` holds one box, which nothing in it covers, so the walk
/// ends without a match there.
pub(super) fn place_in_viewport(
    owner: &PipelineOwner,
    position: &ScrollPosition,
    target: RenderId,
) -> Option<PlaceInViewport> {
    use flui_objects::{
        RenderShrinkWrappingViewport, RenderSliverWheel, RenderViewport, WheelGeometry,
    };
    use flui_rendering::constraints::GrowthDirection;
    use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;

    let tree = owner.render_tree();
    let mut child = target;
    let mut obstruction = 0.0_f64;
    let mut on_wheel = None;
    let mut is_in_inner_viewport = false;
    while let Some(parent) = tree.parent(child) {
        obstruction += owner.pinned_before(child);
        // Slivers in a box: a viewport, of whatever type.
        let is_viewport = tree
            .get(child)
            .is_some_and(|node| node.as_sliver().is_some())
            && tree.get(parent).is_some_and(|node| node.as_box().is_some());
        // A shrink-wrapping viewport, as the scroll view of a list's item is, lays its slivers out
        // forward from its leading edge.
        let viewport = owner
            .render_object::<RenderViewport<ScrollPosition>>(parent)
            .map(|viewport| (viewport.offset(), viewport.anchor()))
            .or_else(|| {
                owner
                    .render_object::<RenderShrinkWrappingViewport<ScrollPosition>>(parent)
                    .map(|viewport| (viewport.offset(), 0.0))
            });
        if let Some((offset, anchor)) = viewport
            && offset.ptr_eq(position)
        {
            return Some(PlaceInViewport {
                obstruction,
                // As the layout ran it: a viewport asked for a center past its slivers lays out
                // by its last.
                is_reverse_half: owner.sliver_layout(child).is_some_and(|(constraints, _)| {
                    constraints.growth_direction == GrowthDirection::Reverse
                }),
                anchor,
                is_in_inner_viewport,
                on_wheel,
            });
        }
        if is_viewport {
            obstruction = 0.0;
            on_wheel = None;
            is_in_inner_viewport = true;
        } else if let Some(wheel) = owner.render_object::<RenderSliverWheel>(parent) {
            let data = tree.get(child).and_then(|node| node.parent_data());
            let data = data.and_then(|data| data.downcast_ref::<SliverMultiBoxAdaptorParentData>());
            on_wheel = data.map(|data| {
                let index = data.index;
                let config = wheel.config();
                let geometry = owner.sliver_layout(parent).and_then(|(constraints, _)| {
                    WheelGeometry::try_new(
                        &config.shape,
                        config.item_extent,
                        constraints.viewport_main_axis_extent,
                        constraints.cross_axis_extent,
                    )
                });
                PlaceOnWheel {
                    centred_at: index as f64 * config.item_extent.get(),
                    shows: geometry.is_some_and(|geometry| {
                        let extents = position.extents_snapshot();
                        let rest = extents
                            .pixels
                            .min(extents.max_scroll_extent)
                            .max(extents.min_scroll_extent);
                        let rest = geometry.settled(rest, f64::INFINITY);
                        rest == geometry.offset_of(index) || geometry.shows_whole(index, rest)
                    }),
                }
            });
        }
        child = parent;
    }
    None
}

/// Where `target` is in the viewport driven by `controller` ([`place_in_viewport`]); `None` for a
/// target that is not in that viewport.
fn place_of_target(
    pipeline: Option<&WeakPipelineCell>,
    controller: &ScrollController,
    target: RenderId,
) -> Option<PlaceInViewport> {
    let pipeline = pipeline.and_then(WeakPipelineCell::upgrade)?;
    pipeline
        .try_with_layout(|owner| place_in_viewport(owner, &controller.position(), target))
        .flatten()
}

impl PlaceOnWheel {
    /// Where to turn the wheel to show the item: nowhere where it shows, else to its centre.
    ///
    /// The hidden part of a rectangle is no measure of the way: near the edge of the cylinder an
    /// item turns further than it moves on the screen.
    fn hidden(self) -> Option<f64> {
        (!self.shows).then_some(self.centred_at)
    }
}

/// The unobstructed viewport span along the scroll axis after removing
/// `obstruction` from the leading edge (`start` when `!from_end`, `end` when
/// `from_end`), clamped so `start <= end`.
fn unobstructed_span(
    viewport_start: f64,
    viewport_end: f64,
    obstruction: f64,
    from_end: bool,
) -> (f64, f64) {
    let inset = if obstruction.is_finite() {
        obstruction.max(0.0)
    } else {
        0.0
    };
    if from_end {
        (viewport_start, (viewport_end - inset).max(viewport_start))
    } else {
        ((viewport_start + inset).min(viewport_end), viewport_end)
    }
}

/// A scrollable as the reveal scope of the focus inside it
/// (`focus_reveal.rs`): it moves its offset until the rectangle shows in its
/// viewport, by the programmatic step a semantic reveal takes through the
/// chain, then hands what of the rectangle lies in its viewport to the
/// scope above. The viewport's geometry is the scrollable's own focus node,
/// whose `Focus` wraps the whole scroll view.
///
/// A control that scrolls its own content, as a text field scrolls its text, is
/// the scope of the focus inside it in the same way ([`Self::of_control`]).
pub(crate) struct ScrollReveal {
    viewport: RefCell<Rc<FocusNode>>,
    motion: RefCell<Option<RevealMove>>,
    parent: RefCell<Option<SharedRevealTarget>>,
}

impl ScrollReveal {
    pub(crate) fn new(viewport: Rc<FocusNode>) -> Self {
        Self {
            viewport: RefCell::new(viewport),
            motion: RefCell::new(None),
            parent: RefCell::new(None),
        }
    }

    /// Take the configuration of a build of a control that shows its content
    /// through `controller` along `axis`, in the box of `viewport`.
    pub(crate) fn of_control(
        &self,
        viewport: &Rc<FocusNode>,
        controller: &ScrollController,
        axis: Axis,
        ctx: &dyn BuildContext,
    ) {
        let replaced = self.viewport.replace(Rc::clone(viewport));
        let moved = controller.clone();
        let motion = RevealMove {
            move_to: Rc::new(move |target, _cause| {
                let to = match target {
                    SemanticTarget::Offset(offset) => offset,
                    SemanticTarget::Reveal(by) | SemanticTarget::Step { distance: by, .. } => {
                        moved.pixels() + by
                    }
                };
                match moved.jump_to(to) {
                    Ok(()) => ActionOutcome::Performed,
                    Err(_) => ActionOutcome::NotPerformed,
                }
            }),
            controller: controller.clone(),
            pipeline: None,
            axis,
            reversed: false,
        };
        self.configure(Some(motion), ctx);
        drop(replaced);
    }

    /// Bring `rect`, in root coordinates, into view in the scopes around this one, as [`RevealTarget::reveal`].
    pub(crate) fn reveal_around(&self, rect: Rect<f64>, clearance: f64, target: Option<RenderId>) {
        let around = self.parent.borrow().clone();
        if let Some(around) = around {
            around.reveal(rect, clearance, target);
        }
    }

    /// [`RevealTarget::room`] of the scopes around this one.
    pub(crate) fn room_around(&self) -> Size<f64> {
        room_under(Size::ZERO, self.parent.borrow().as_ref())
    }

    /// Take the configuration of a build: how to move (none for a scrollable
    /// that is not a scroll view) and the scope above.
    fn configure(&self, motion: Option<RevealMove>, ctx: &dyn BuildContext) {
        let parent = FocusRevealScope::of(ctx);
        let outgoing = (self.motion.replace(motion), self.parent.replace(parent));
        drop(outgoing);
    }
}

impl RevealTarget for ScrollReveal {
    fn reveal(&self, rect: Rect<f64>, clearance: f64, target: Option<RenderId>) {
        let motion = self.motion.borrow().clone();
        let parent = self.parent.borrow().clone();
        let viewport = Rc::clone(&self.viewport.borrow());
        let viewport = viewport.rect();
        let mut shown = rect;
        if let Some(motion) = motion
            && viewport.width() > 0.0
            && viewport.height() > 0.0
        {
            let place = target
                .and_then(|id| place_of_target(motion.pipeline.as_ref(), &motion.controller, id));
            let (start, end, viewport_start, viewport_end) = match motion.axis {
                Axis::Vertical => (rect.top(), rect.bottom(), viewport.top(), viewport.bottom()),
                Axis::Horizontal => (rect.left(), rect.right(), viewport.left(), viewport.right()),
            };
            if let Some(item) = place.and_then(|place| place.on_wheel) {
                if let Some(offset) = item.hidden() {
                    let _ =
                        (motion.move_to)(SemanticTarget::Offset(offset), ScrollCause::Programmatic);
                    // The item is in the middle of it now.
                    shown = viewport;
                }
            } else {
                let (obstruction, reverse_half) = place.map_or((0.0, false), |place| {
                    (place.obstruction, place.is_reverse_half)
                });
                let (effective_start, effective_end) = unobstructed_span(
                    viewport_start,
                    viewport_end,
                    obstruction,
                    motion.reversed ^ reverse_half,
                );
                let clearance = match motion.axis {
                    Axis::Vertical => clearance,
                    Axis::Horizontal => 0.0,
                };
                let distance =
                    reveal_distance_clear_by(clearance, start, end, effective_start, effective_end);
                shown = motion.moved_by(distance, shown);
            }
            // The enclosing scope reveals what shows here, not the parts
            // this viewport clips.
            shown = shown.intersect(&viewport).unwrap_or(viewport);
        }
        if let Some(parent) = parent {
            parent.reveal(shown, clearance, target);
        }
    }

    fn room(&self) -> Size<f64> {
        let above = self.parent.borrow().clone();
        // The extent it was laid out in, which no zoom of a scene around it changes.
        let own = self.motion.borrow().as_ref().map_or(Size::ZERO, |motion| {
            let extent = motion.controller.viewport_dimension_pixels();
            match motion.axis {
                Axis::Vertical => Size::new(0.0, extent),
                Axis::Horizontal => Size::new(extent, 0.0),
            }
        });
        room_under(own, above.as_ref())
    }
}

/// Where a scroll key takes a scrollable along `axis`, or `None` for a key
/// it does not scroll by. Arrow keys follow the axis and the resolved
/// orientation (`reversed` includes RTL); PageUp, PageDown and Space move a
/// page of the viewport along a vertical axis; Home and End go to the extents, or
/// to the first and the last of the `items` its offset counts.
///
/// Under a policy that counts in targets an arrow goes to the next one, and a
/// page key at least that far ([`ScrollOwner::step_by`]).
///
/// A scrollable with any other `snap` policy turns the policy's pages instead: every
/// arrow along the axis, PageUp, PageDown and Space (on either axis) is a
/// nominal flick toward the next target in that direction, so the key lands
/// where a release would. Along a horizontal axis PageDown and Space go to
/// the next target in reading order whatever the direction, since targets are
/// laid out in reading order.
fn key_target(
    event: &KeyEvent,
    axis: Axis,
    reversed: bool,
    item_step: f64,
    owner: &ScrollOwner,
    snap: Option<&dyn SnapPolicy>,
    items: Option<&dyn CountedItems>,
) -> Option<f64> {
    let commands = command_modifiers(event.modifiers);
    let shifted = commands == Modifiers::SHIFT;
    if !(commands.is_empty() || shifted && event.code == Code::Space) {
        return None;
    }
    let position = &owner.controller().position();
    let page = (position.viewport_dimension() * A11Y_SCROLL_STEP).max(0.0);
    let pixels = position.extents_snapshot().pixels;
    // `forward`: the way the offset grows.
    let step = |forward: bool, unit: StepUnit| {
        match owner.step_by(unit, forward, page) {
            ItemStep::To(target) => return Some(target),
            ItemStep::Refused => return None,
            ItemStep::Distance => {}
        }
        let distance = match unit {
            StepUnit::Item => item_step.min(page.max(1.0)),
            StepUnit::Page => page,
        };
        Some(match snap {
            Some(snap) => next_snap_target(position, snap, forward),
            None => pixels + if forward { distance } else { -distance },
        })
    };
    let ends = || items?.ends(owner.step_base());
    let named = match &event.key {
        Key::Named(named) => Some(*named),
        _ => None,
    };
    // Page keys on a horizontal axis ignore the reading direction.
    let page_reversed = axis == Axis::Vertical && reversed;
    match (axis, named) {
        (Axis::Vertical, Some(NamedKey::ArrowDown))
        | (Axis::Horizontal, Some(NamedKey::ArrowRight)) => step(!reversed, StepUnit::Item),
        (Axis::Vertical, Some(NamedKey::ArrowUp))
        | (Axis::Horizontal, Some(NamedKey::ArrowLeft)) => step(reversed, StepUnit::Item),
        (axis, Some(NamedKey::PageDown)) if axis == Axis::Vertical || snap.is_some() => {
            step(!page_reversed, StepUnit::Page)
        }
        (axis, Some(NamedKey::PageUp)) if axis == Axis::Vertical || snap.is_some() => {
            step(page_reversed, StepUnit::Page)
        }
        (axis, _) if event.code == Code::Space && (axis == Axis::Vertical || snap.is_some()) => {
            step(shifted == page_reversed, StepUnit::Page)
        }
        (_, Some(NamedKey::Home)) => {
            Some(ends().map_or_else(|| position.min_scroll_extent(), |[first, _]| first))
        }
        (_, Some(NamedKey::End)) => {
            Some(ends().map_or_else(|| position.max_scroll_extent(), |[_, last]| last))
        }
        _ => None,
    }
}

/// The target after the one a release from `position` would rest on, the way
/// the offset grows (`forward`) or back: from where a release would rest, so
/// a scrollable that came to rest a hair off its page still turns a whole one.
fn next_snap_target(position: &ScrollPosition, snap: &dyn SnapPolicy, forward: bool) -> f64 {
    let metrics = ScrollMetrics::from(position);
    let rest = snap.target(&metrics, 0.0);
    snap_target_beyond(rest, metrics, snap, forward)
}

/// The target after `rest`, one of those `snap` rests on, the way the offset grows (`forward`) or back.
fn snap_target_beyond(
    rest: f64,
    mut metrics: ScrollMetrics,
    snap: &dyn SnapPolicy,
    forward: bool,
) -> f64 {
    metrics.pixels = rest;
    let flick = if forward {
        SNAP_KEY_FLICK
    } else {
        -SNAP_KEY_FLICK
    };
    snap.target(&metrics, flick)
}

/// Where an arrow key along `axis` moves an anchored drag: the next anchor
/// the way the arrow points, or `None` for any other key. `reversed` is the
/// scroll orientation the drag's offset is mapped through; an arrow moves the
/// dragged content, not the view, so it is read the other way round.
fn anchored_key_target(
    event: &KeyEvent,
    axis: Axis,
    reversed: bool,
    position: &ScrollPosition,
    snap: Option<&dyn SnapPolicy>,
) -> Option<f64> {
    let snap = snap?;
    if !command_modifiers(event.modifiers).is_empty() {
        return None;
    }
    let Key::Named(named) = &event.key else {
        return None;
    };
    let toward_end = match (axis, named) {
        (Axis::Vertical, NamedKey::ArrowDown) | (Axis::Horizontal, NamedKey::ArrowRight) => true,
        (Axis::Vertical, NamedKey::ArrowUp) | (Axis::Horizontal, NamedKey::ArrowLeft) => false,
        _ => return None,
    };
    Some(next_snap_target(position, snap, toward_end == reversed))
}

/// Service a command `controller` queued through the owner serving it, and
/// rebuild its release run when the notify brought new content extents (the
/// flush after a layout). With no owner yet, the command waits: the build
/// that creates the owner services it.
fn service_pending_command(
    owner: &RefCell<Option<Rc<ScrollOwner>>>,
    controller: &ScrollController,
) {
    let current = owner.borrow().clone();
    if let Some(owner) = current
        && owner.controller().position().ptr_eq(&controller.position())
    {
        owner.follow_content_extents();
        owner.service_pending_command();
    }
}

/// The position of a scroll view that is a stop of Tab: its node takes the focus the scrollable
/// has, and the ring marks it. A view of its own, so that a change of the focus builds this alone.
#[derive(Clone, StatelessView)]
struct PositionStop {
    semantics: Semantics,
    content: BoxedView,
}

impl StatelessView for PositionStop {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let ringed = FocusRing::new(self.content.clone());
        let semantics = self.semantics.clone();
        // The scrollable's own `Focus` is the nearest above.
        match Focus::maybe_of(ctx).filter(|node| node.can_request_focus()) {
            Some(node) => semantics
                .focusable(true)
                .stands_for(&node)
                .focused(node.has_primary_focus())
                .on_focus(move |_ctx| focus_as_asked(&node)),
            None => semantics,
        }
        .child(ringed)
    }
}

/// Whether the content of `position` is larger than its viewport.
fn can_move(position: &ScrollPosition) -> bool {
    position.max_scroll_extent() > position.min_scroll_extent()
}

/// Native range adjustment and directional actions share the gesture activity and physics path.
/// A page step moves [`A11Y_SCROLL_STEP`] of the viewport, an item step a unit of the wheel (its
/// line distance vertically, its character distance horizontally), never more than a page.
fn scroll_semantics(
    controller: ScrollController,
    pipeline: Option<WeakPipelineCell>,
    direction: AxisDirection,
    move_to: SemanticMove,
    config: &ScrollViewConfig,
    position_label: MessageText,
) -> (Semantics, Semantics) {
    let (axis, reversed) = (direction.axis(), direction.is_reversed());
    // AccessKit's item: a line when scrolling vertically, a character when scrolling horizontally.
    let item_step = match config.scroll_direction {
        Axis::Vertical => config.wheel_distances.line,
        Axis::Horizontal => config.wheel_distances.character,
    };
    let items = config.items.clone();
    let mut semantics = Semantics::new()
        .container(true)
        .role(flui_semantics::SemanticsRole::ScrollView)
        .scroll_source(controller.position(), direction);
    // A control is named where its value and its focus are, on the position.
    let (view_label, position_label) = match (config.semantic_label.clone(), config.is_tab_stop) {
        (Some(label), true) => (None, label),
        (label, _) => (label, String::from(position_label)),
    };
    if let Some(label) = view_label {
        semantics = semantics.label(label);
    }
    // AccessKit only admits native value writes on adjustable control roles.
    // The slider is a merge boundary: under a `MergeSemantics` it stays the
    // scroll view's child node, as it is outside one, rather than folding its
    // numeric range into a `ScrollView`, which ARIA gives no range.
    let adjustment = Semantics::new()
        .container(true)
        .merge_boundary(true)
        .explicit_child_nodes(true)
        .role(flui_semantics::SemanticsRole::Slider)
        .label(position_label)
        .scroll_source(controller.position(), direction);
    let (semantics, adjustment) = match &items {
        Some(items) => (
            semantics.scroll_items(Rc::clone(items) as Rc<dyn ScrollItems>),
            adjustment.scroll_items(Rc::clone(items) as Rc<dyn ScrollItems>),
        ),
        None => (semantics, adjustment),
    };
    let numbered = controller.clone();
    let reveal_controller = controller.clone();
    let offset_controller = controller.clone();
    let step: Rc<dyn Fn(bool, SemanticsScrollUnit, StepUnit) -> ActionOutcome> = {
        let move_to = Rc::clone(&move_to);
        Rc::new(move |increase, unit, counted| {
            let page = controller.position().viewport_dimension() * A11Y_SCROLL_STEP;
            let delta = match unit {
                SemanticsScrollUnit::Item => item_step.min(page),
                _ => page,
            };
            move_to(
                SemanticTarget::Step {
                    distance: if increase { delta } else { -delta },
                    unit: counted,
                },
                ScrollCause::UserInput,
            )
        })
    };
    let reveal = Rc::clone(&move_to);
    let semantics = semantics.on_scroll_into_view(move |_ctx, request| {
        let Some(Reveal {
            target_rect,
            viewport_rect,
            scroll_position,
            target_render_object,
        }) = request
        else {
            return ActionOutcome::NotPerformed;
        };
        let (start, end, viewport_start, viewport_end) = match axis {
            Axis::Vertical => (
                target_rect.top(),
                target_rect.bottom(),
                viewport_rect.top(),
                viewport_rect.bottom(),
            ),
            Axis::Horizontal => (
                target_rect.left(),
                target_rect.right(),
                viewport_rect.left(),
                viewport_rect.right(),
            ),
        };
        let place = target_render_object
            .and_then(|id| place_of_target(pipeline.as_ref(), &reveal_controller, id));
        if let Some(item) = place.and_then(|place| place.on_wheel) {
            // One that shows stops a wheel in motion, as it does a list, and rests on an item.
            let to = item
                .hidden()
                .map_or(SemanticTarget::Reveal(0.0), SemanticTarget::Offset);
            return reveal(to, ScrollCause::Programmatic);
        }
        let Some(sampled_pixels) = scroll_position else {
            return ActionOutcome::NotPerformed;
        };
        let current_pixels = reveal_controller.pixels();
        let difference = current_pixels - sampled_pixels;
        if !sampled_pixels.is_finite() || !current_pixels.is_finite() || !difference.is_finite() {
            return ActionOutcome::NotPerformed;
        }
        // The published geometry may precede an earlier reveal in this same
        // callback walk. Project that measured target into the current offset.
        let displacement = if reversed { -difference } else { difference };
        let start = start - displacement;
        let end = end - displacement;
        if !start.is_finite() || !end.is_finite() {
            return ActionOutcome::NotPerformed;
        }
        let (obstruction, reverse_half) = place.map_or((0.0, false), |place| {
            (place.obstruction, place.is_reverse_half)
        });
        let (effective_start, effective_end) = unobstructed_span(
            viewport_start,
            viewport_end,
            obstruction,
            reversed ^ reverse_half,
        );
        // A target larger than the unobstructed viewport already exposing both
        // edges stays put; otherwise move the nearest obscured edge into view.
        let delta = reveal_distance(start, end, effective_start, effective_end);
        reveal(
            SemanticTarget::Reveal(if reversed { -delta } else { delta }),
            ScrollCause::Programmatic,
        )
    });
    let set = move_to;
    // A platform's offset runs from the top or left edge, the order the
    // position is published in: a scrollable growing up or to the left
    // mirrors it back into its own pixels.
    let to_offset = Rc::clone(&set);
    let semantics = semantics.on_set_scroll_offset(move |_ctx, offset| {
        let visual = match axis {
            Axis::Vertical => offset.dy,
            Axis::Horizontal => offset.dx,
        };
        let pixels = if reversed {
            let position = offset_controller.position();
            position.min_scroll_extent() + position.max_scroll_extent() - visual
        } else {
            visual
        };
        if !pixels.is_finite() {
            return ActionOutcome::NotPerformed;
        }
        to_offset(SemanticTarget::Offset(pixels), ScrollCause::UserInput)
    });
    let increase = Rc::clone(&step);
    let decrease = Rc::clone(&step);
    let adjustment = adjustment
        .on_set_numeric_value(move |_ctx, value| {
            let offset = match &items {
                Some(items) => {
                    let from = numbered.pixels();
                    let item = items.item_at(from).and_then(|now| {
                        let last = now.count() - 1;
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "rounded and at least 0; `as` saturates, and `min` bounds it"
                        )]
                        value
                            .is_finite()
                            .then(|| (value.round().max(0.0) as usize).min(last))
                    });
                    item.and_then(|item| items.offset_of(item, from))
                }
                None => Some(value),
            };
            match offset {
                Some(offset) => set(SemanticTarget::Offset(offset), ScrollCause::UserInput),
                None => ActionOutcome::NotPerformed,
            }
        })
        .on_increment(move |_ctx| increase(true, SemanticsScrollUnit::Page, StepUnit::Item))
        .on_decrement(move |_ctx| decrease(false, SemanticsScrollUnit::Page, StepUnit::Item));
    let forward = Rc::clone(&step);
    let semantics = match axis {
        Axis::Vertical => semantics
            .on_scroll_down(move |_ctx, unit| forward(!reversed, unit, counted_unit(unit)))
            .on_scroll_up(move |_ctx, unit| step(reversed, unit, counted_unit(unit))),
        Axis::Horizontal => semantics
            .on_scroll_right(move |_ctx, unit| forward(!reversed, unit, counted_unit(unit)))
            .on_scroll_left(move |_ctx, unit| step(reversed, unit, counted_unit(unit))),
    };
    (semantics, adjustment)
}

/// How far a packet turns along `axis`, in its own unit.
///
/// A plain mouse wheel only reports vertical ticks. With Shift held, a tick
/// that carries no horizontal component scrolls horizontally instead, the
/// desktop convention on Windows and Linux; a vertical scrollable then takes
/// nothing from it, so an enclosing horizontal one can. Fingers on a trackpad
/// choose the direction themselves: a step of their gesture, which has a phase,
/// keeps its axis, or a straight one would jump to the other. A device that already
/// reports horizontal motion (a tilt wheel, or macOS, which swaps
/// the axes itself) is passed through unchanged.
fn wheel_axis_part(axis: Axis, data: &ScrollEvent) -> f64 {
    let shifted =
        data.phase.is_none() && data.modifiers.contains(Modifiers::SHIFT) && data.delta.x() == 0.0;
    match axis {
        Axis::Vertical if shifted => 0.0,
        Axis::Vertical => data.delta.y(),
        Axis::Horizontal if shifted => data.delta.y(),
        Axis::Horizontal => data.delta.x(),
    }
}

/// The part of a wheel tick that moves a scrollable along `axis`
/// ([`wheel_axis_part`]), in pixels.
pub(crate) fn wheel_axis_delta(
    axis: Axis,
    data: &ScrollEvent,
    viewport_dimension: f64,
    preferences: &WheelPreferences,
    distances: WheelScrollDistances,
) -> f64 {
    if (data.delta.unit() == ScrollUnit::Pages
        || (data.delta.unit() == ScrollUnit::Detents && axis == Axis::Vertical))
        && (!viewport_dimension.is_finite() || viewport_dimension < 0.0)
    {
        return 0.0;
    }
    let delta = wheel_axis_part(axis, data);
    let pixels_per_unit = match data.delta.unit() {
        ScrollUnit::Pixels => 1.0,
        // Environment-translated lines bypass native lines-per-detent counts.
        ScrollUnit::Lines => distances.line,
        ScrollUnit::Pages => viewport_dimension,
        ScrollUnit::Detents => match axis {
            Axis::Vertical => match preferences.vertical().unwrap_or(WheelStep::Lines(1)) {
                WheelStep::Lines(count) => {
                    let distance = f64::from(count) * distances.line;
                    if !distance.is_finite() {
                        return 0.0;
                    }
                    // Win32 recommends page-like behavior when the configured
                    // line count exceeds the viewport. This cap applies only to
                    // raw detents, never to already translated line packets.
                    distance.min(viewport_dimension)
                }
                WheelStep::Page => viewport_dimension,
                _ => return 0.0,
            },
            Axis::Horizontal => {
                f64::from(preferences.horizontal_characters().unwrap_or(1)) * distances.character
            }
        },
        _ => return 0.0,
    };
    let distance = delta * pixels_per_unit;
    if pixels_per_unit.is_finite() && pixels_per_unit >= 0.0 && distance.is_finite() {
        distance
    } else {
        0.0
    }
}
