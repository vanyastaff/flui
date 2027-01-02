//! The gestures the agent answers in the application (ADR-0400 §2): `element.tap`, `double_tap`,
//! `long_press`, `drag_to`, `swipe`, `fling`, `pinch` and `scroll_into_view`
//! (`scroll_until_visible` is [`agent_scroll`](super::agent_scroll)'s, `type_text` and `press_keys`
//! are [`agent_typing`](super::agent_typing)'s).
//!
//! Each is held ([`agent_held`](super::agent_held)) until its target is ready, then performed in
//! the turn it passed, aimed at that frame's bounds:
//!
//! - **Ready.** A locator is resolved again at each attempt, in the application: none holds on
//!   (and answers `not_found` at the timeout), several under a strict pick answer `ambiguous`
//!   with every candidate. The element must pass every actionability check on one frame
//!   (attached, visible, stable over two frames, enabled, receives the hit; the check
//!   `element.actionability` answers with), or only attached under `force`. An element handle
//!   that is no longer attached answers `gone`. A point the call names is ready at once.
//! - **Path.** The call's `via`, synthetic when it names none. Synthetic input is composed by
//!   [`gestures`] from where the act lands and injected through
//!   the call's driver lease, as `input.inject` is. The semantic path performs the semantics action
//!   that does the same where the gesture has one (a primary tap invokes),
//!   and otherwise falls back to synthetic input unless the call requires the semantic
//!   path; `scroll_into_view`, which has only the semantics action, takes it unless the call
//!   requires synthetic input. The `os` path is the driver's: the agent refuses it. Every gesture
//!   asks [`takes_semantic_path`] before it is held.
//! - **Pointer.** A tap, a double tap and a drag play with the window's primary pointer
//!   ([`primary_pointer`]), the stroke gestures and a long press with a touch contact; what the
//!   call leaves unnamed comes from the window's gesture settings ([`window_defaults`]).
//! - **Answer.** What performing it answers: the injection's outcome once a frame has passed since
//!   its last tick, or the semantics action's, naming the element acted on.

use std::time::Duration;

use flui_interaction::gesture::GestureSettings;
use flui_platform::TargetPlatform;
use flui_platform::input::pointer::PointerKind;
use flui_protocol::input::gestures::{self, Aim, Defaults, GestureError};
use flui_protocol::method::{self, Method};
use flui_protocol::{
    act::ActOutcome, act::ActParams, act::ActionRequest, act::ActionabilityCheck,
    act::ActionabilityParams, act::EffectKind, geometry::LogicalPoint, input::Direction,
    input::DragParams, input::GestureOptions, input::InputPath, input::LongPressParams,
    input::PinchParams, input::PointerButton, input::PointerDevice, input::ScrollIntoViewParams,
    input::SwipeParams, input::TapParams, locator::Locator, locator::Target, snapshot::Snapshot,
    tree::ElementRef, tree::WindowId, wire::ActionName,
};

use super::agent::{
    self, AgentError, IssuedHandles, ReplySender, ServeOutcome, record_issued_outcome, send_reply,
};
use super::agent_held::{Attempt, AttemptContext, HeldAct, Holding};
use super::agent_input::{self, Injecting};
use super::agent_lease::{InputThrough, hold};
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::input_lowering::Script;
use crate::presentation::PresentationState;

/// What a gesture aims at, as the call named it.
pub(super) enum GestureTarget {
    /// An element, by its handle.
    Element(ElementRef),
    /// The element a locator resolves to at each attempt.
    Locator(Locator),
    /// A point in the window.
    Point(LogicalPoint),
}

impl GestureTarget {
    /// `target`, asked of `window`.
    ///
    /// # Errors
    ///
    /// `invalid_argument` for a point in another window, or a target of a kind this agent does
    /// not know.
    pub(super) fn try_new(target: &Target, window: WindowId) -> Result<Self, AgentError> {
        match target {
            Target::Element(element) => Ok(Self::Element(*element)),
            Target::Locator(locator) => Ok(Self::Locator(locator.clone())),
            Target::Point { window: named, at } if *named == window => Ok(Self::Point(*at)),
            Target::Point { .. } => Err(AgentError::InvalidArgument {
                reason: "a gesture's points are in the window it is asked of",
            }),
            _ => Err(AgentError::InvalidArgument {
                reason: "this app's agent does not know that kind of target",
            }),
        }
    }

    const fn is_point(&self) -> bool {
        matches!(self, Self::Point(_))
    }
}

/// What a target must pass before the act performs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Checks {
    /// Every actionability check.
    All,
    /// Only attached: `force`, or an act that needs no hit (scrolling an element into view).
    Attached,
}

/// Where a target stands at one attempt.
pub(super) enum Readiness {
    /// Ready: the element (none for a point) and where the act lands (none for an element with
    /// no visible part, which only an act that needs no point can take).
    Ready(Option<ElementRef>, Option<Aim>),
    /// Not yet, a tree that the next frame may mend among it: why, which a timeout answers.
    NotYet(AgentError),
    /// Never: the answer.
    Failed(AgentError),
}

/// Where `target` stands in `ctx`'s window now, against `checks`.
pub(super) fn readiness(
    ctx: &mut AttemptContext<'_>,
    target: &GestureTarget,
    checks: Checks,
) -> Readiness {
    let (element, located) = match target {
        GestureTarget::Point(at) => return Readiness::Ready(None, Some(Aim::new(*at, None))),
        GestureTarget::Element(element) => (*element, false),
        GestureTarget::Locator(locator) => match agent::resolve(ctx.state, ctx.window, locator) {
            Ok(element) => (ElementRef::new(ctx.window, element), true),
            Err(error) if awaits_a_frame(&error) => return Readiness::NotYet(error),
            Err(error) => return Readiness::Failed(error),
        },
    };
    ctx.if_panics.set(AgentError::ResolvePanicked {
        element: element.element,
    });
    let (mut facts, shown, compared) = match agent::actionability(
        ctx.state,
        ctx.window,
        &ActionabilityParams::new(element),
        ctx.caught,
    ) {
        Ok(read) => (read.reading.facts, read.reading.shown, read.compared),
        Err(
            error @ (AgentError::NoTreeYet
            | AgentError::Malformed
            | AgentError::RenderTreeBusy
            | AgentError::TreeBusy(_)),
        ) => return Readiness::NotYet(error),
        Err(error) => return Readiness::Failed(error),
    };
    if !facts.attached {
        // A locator resolves again at the next attempt; a handle names an element that is gone.
        return if located {
            Readiness::NotYet(AgentError::NoMatch)
        } else {
            Readiness::Failed(AgentError::NodeNotFound {
                element: element.element,
                issued: agent::was_issued(ctx.state, element.element),
            })
        };
    }
    let unmet = match checks {
        Checks::All if compared => facts.first_failed(),
        // Nothing says yet whether it holds still (no frame since its last read, with work
        // pending): that holds the act back, but a check the committed tree fails outright is
        // the one an answer names.
        // Below, `facts` is read only for where the act lands, never for `stable`.
        Checks::All => {
            facts.stable = true;
            facts
                .first_failed()
                .or(Some(flui_protocol::act::ActionabilityCheck::Stable))
        }
        Checks::Attached => None,
    };
    if let Some(failed) = unmet {
        return Readiness::NotYet(AgentError::NotActionable {
            failed,
            covered_by: facts.covered_by,
        });
    }
    // The act lands in the part of the element shown, and takes its extent from that part: the
    // whole bounds stand in only when nothing of it shows (an act under `force`, a scroll into
    // view).
    let region = shown.or(facts.rect);
    let aim = facts
        .point
        .or_else(|| region.map(|region| region.center()))
        .map(|point| Aim::new(point, region));
    Readiness::Ready(Some(element), aim)
}

/// The element `target` names in `ctx`'s window now, asked nothing but whether the tree has it.
fn named(ctx: &AttemptContext<'_>, target: &GestureTarget) -> Readiness {
    match target {
        GestureTarget::Point(at) => Readiness::Ready(None, Some(Aim::new(*at, None))),
        GestureTarget::Element(element) => Readiness::Ready(Some(*element), None),
        GestureTarget::Locator(locator) => match agent::resolve(ctx.state, ctx.window, locator) {
            Ok(element) => Readiness::Ready(Some(ElementRef::new(ctx.window, element)), None),
            Err(error) if awaits_a_frame(&error) => Readiness::NotYet(error),
            Err(error) => Readiness::Failed(error),
        },
    }
}

/// Whether a locator that did not resolve for `error` may resolve in the tree of a later frame.
const fn awaits_a_frame(error: &AgentError) -> bool {
    matches!(
        error,
        AgentError::NoMatch | AgentError::NoTreeYet | AgentError::Malformed
    )
}

/// Why an act that needs a point has none: its element shows no visible part.
pub(super) fn no_point() -> AgentError {
    AgentError::NotActionable {
        failed: ActionabilityCheck::Visible,
        covered_by: None,
    }
}

/// The pointer input a gesture composes from where it lands.
pub(super) enum ComposedGesture {
    Tap(PointerButton),
    DoubleTap(PointerButton),
    LongPress(Option<u64>),
    Drag,
    Swipe {
        direction: Direction,
        distance: Option<f64>,
        velocity: Option<f64>,
        fling: bool,
    },
    Pinch(f64),
}

impl ComposedGesture {
    /// The sequence, landing at `aim` and, for a drag, dropped at `to`, with what the call leaves
    /// unnamed taken from `settings`, the window's gesture settings ([`window_defaults`]).
    fn sequence(
        &self,
        aim: Aim,
        to: Option<Aim>,
        settings: &WindowGestures,
    ) -> Result<flui_protocol::input::ActionSequence, AgentError> {
        let unplayable = |error: GestureError| AgentError::UnplayableInput(error.to_string());
        let defaults = window_defaults(settings, self)?;
        Ok(match *self {
            Self::Tap(button) => gestures::tap(aim.point, button, &defaults),
            Self::DoubleTap(button) => gestures::double_tap(aim.point, button, &defaults),
            Self::LongPress(duration_ms) => gestures::long_press(aim.point, duration_ms, &defaults),
            Self::Drag => {
                let to = to.map_or(aim.point, |to| to.point);
                gestures::drag(aim.point, to, &defaults).map_err(unplayable)?
            }
            Self::Swipe {
                direction,
                distance,
                velocity,
                fling,
            } => gestures::swipe(aim, direction, distance, velocity, fling, &defaults)
                .map_err(unplayable)?,
            Self::Pinch(scale) => {
                let pinch = gestures::pinch(aim, scale).map_err(unplayable)?;
                // A pinch whose scale change does not pass the slop starts no scale in this
                // window.
                if !settings.touch.exceeds_scale_slop(scale) {
                    return Err(AgentError::UnplayableInput(format!(
                        "a pinch to a scale of {scale} does not pass this window's scale slop of \
                         {}",
                        settings.touch.scale_slop()
                    )));
                }
                pinch
            }
        })
    }
}

/// The pointer a window's platform is used with first: a touch contact on Android, iOS and
/// Fuchsia, a mouse elsewhere. A composed tap, double tap and drag play with it, and the audit's
/// target-size minimum is its.
pub(super) fn primary_pointer(state: &PresentationState) -> PointerKind {
    match state.platform {
        TargetPlatform::Android | TargetPlatform::iOS | TargetPlatform::Fuchsia => {
            PointerKind::Touch
        }
        _ => PointerKind::Mouse,
    }
}

/// The gesture settings of a window, for the pointer kinds a composed gesture plays: its primary
/// pointer (a tap, a double tap, a drag) and a touch contact (a long press, a swipe, a fling, a
/// pinch).
pub(super) struct WindowGestures {
    /// The window's primary pointer ([`primary_pointer`]).
    primary: PointerKind,
    /// The settings of [`Self::primary`].
    pointer: GestureSettings,
    touch: GestureSettings,
}

impl WindowGestures {
    /// `state`'s settings now, its platform's preset with the system's preferences applied.
    fn of(state: &PresentationState) -> Self {
        let provider = state.gesture_settings.provider();
        let primary = primary_pointer(state);
        Self {
            primary,
            pointer: provider.snapshot_for(primary),
            touch: provider.snapshot_for(PointerKind::Touch),
        }
    }
}

/// How much longer than the window's long-press timeout a long press holds, so it outlasts the
/// timeout at the frame that ends it.
const LONG_PRESS_MARGIN_MS: u64 = 300;

/// What a gesture the agent composes in `settings`' window takes where its call names nothing
/// ([`Defaults`]), each by its rule:
///
/// - a long press holds the window's long-press timeout and [`LONG_PRESS_MARGIN_MS`];
/// - a fling's speed is twice the slowest release the window flings a touch at, at least the
///   windowless speed and never above the fastest it reports, so its release flings where the
///   stroke lasts the three samples a velocity is measured from; a swipe moves at that speed and
///   then holds still, so it lifts slower than any fling;
/// - a swipe's stroke is at least twice the window's pan slop for a touch, so it drags;
/// - a tap, a double tap and a drag play with the window's primary pointer ([`primary_pointer`]),
///   and a drag must pass that pointer's pan slop.
///
/// # Errors
///
/// `invalid_argument` for a long press naming no duration in a window whose long-press timeout
/// asks for a press past [`Defaults::LONGEST_LONG_PRESS_MS`], the longest the reply bound counts.
fn window_defaults(
    settings: &WindowGestures,
    composed_gesture: &ComposedGesture,
) -> Result<Defaults, AgentError> {
    let timeout = settings.touch.long_press_timeout();
    let long_press_ms = u64::try_from(timeout.as_millis())
        .unwrap_or(u64::MAX)
        .saturating_add(LONG_PRESS_MARGIN_MS);
    let longest = Defaults::LONGEST_LONG_PRESS_MS;
    if matches!(composed_gesture, ComposedGesture::LongPress(None)) && long_press_ms > longest {
        return Err(AgentError::UnplayableInput(format!(
            "this window's long-press timeout needs a press of {long_press_ms} ms, past the \
             {longest} ms a long press naming no duration may hold: name its duration"
        )));
    }
    let (min_fling, max_fling) = settings.touch.fling_velocity_range_for(PointerKind::Touch);
    let mut defaults = Defaults::WINDOWLESS;
    defaults.long_press_ms = long_press_ms.min(longest);
    defaults.fling_velocity = (2.0 * min_fling)
        .max(Defaults::WINDOWLESS.fling_velocity)
        .min(max_fling);
    defaults.min_stroke = 2.0 * settings.touch.pan_slop_for(PointerKind::Touch);
    defaults.pointer = device_of(settings.primary);
    defaults.min_drag = settings.pointer.pan_slop_for(settings.primary);
    Ok(defaults)
}

/// What a gesture does once its target is ready.
pub(super) enum Perform {
    /// Pointer input composed from where it lands, and whose held input it plays through.
    Input(ComposedGesture, InputThrough),
    /// What is asked of the element through its semantics.
    Semantic(Box<ActParams>),
}

/// A gesture held until its targets are ready.
pub(super) struct GestureAct {
    target: GestureTarget,
    /// A drag's drop target.
    to: Option<GestureTarget>,
    checks: Checks,
    perform: Perform,
    snapshot: Snapshot,
}

impl GestureAct {
    /// One attempt: perform when every target is ready, hold on otherwise, and answer the reason
    /// at the last attempt.
    pub(super) fn attempt(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        reply: &ReplySender<ActOutcome>,
    ) -> Attempt {
        // An assistive technology acts on what the tree names, wherever it stands on the screen.
        let standing = match (&self.perform, self.checks) {
            (Perform::Semantic(_), Checks::Attached) => named(ctx, &self.target),
            _ => readiness(ctx, &self.target, self.checks),
        };
        let (element, aim) = match standing {
            Readiness::Ready(element, aim) => (element, aim),
            Readiness::NotYet(why) => return not_yet(ctx, reply, why),
            Readiness::Failed(error) => return answer(reply, Err(error)),
        };
        let to = match &self.to {
            None => None,
            Some(to) => match readiness(ctx, to, self.checks) {
                Readiness::Ready(_, Some(to)) => Some(to),
                Readiness::Ready(_, None) => return not_yet(ctx, reply, no_point()),
                Readiness::NotYet(why) => return not_yet(ctx, reply, why),
                Readiness::Failed(error) => return answer(reply, Err(error)),
            },
        };
        let snapshot = self.snapshot;
        match &self.perform {
            Perform::Semantic(asked) => {
                let Some(element) = element else {
                    return answer(reply, Err(names_no_element()));
                };
                semantic_act(ctx, reply, element, asked, snapshot)
            }
            Perform::Input(composed_gesture, through) => {
                // Pointer input needs a point to land on.
                let Some(aim) = aim else {
                    return not_yet(ctx, reply, no_point());
                };
                let settings = WindowGestures::of(ctx.state);
                match composed_gesture
                    .sequence(aim, to, &settings)
                    .and_then(|sequence| agent_input::lower(&sequence))
                {
                    Ok(script) => inject(ctx, *through, reply, element, script, snapshot),
                    Err(error) => answer(reply, Err(error)),
                }
            }
        }
    }
}

/// The targets are not ready for `why`: hold on, or answer it at the last attempt, the first at or
/// past the deadline, on a frame or on a turn without one.
fn not_yet(ctx: &AttemptContext<'_>, reply: &ReplySender<ActOutcome>, why: AgentError) -> Attempt {
    if ctx.last {
        return answer(reply, Err(why));
    }
    Attempt::Hold
}

/// Answer `reply` with `result`: the act is done.
pub(super) fn answer(
    reply: &ReplySender<ActOutcome>,
    result: Result<ActOutcome, AgentError>,
) -> Attempt {
    send_reply(reply, None, result);
    Attempt::Done
}

fn names_no_element() -> AgentError {
    AgentError::NotSupported {
        capability: method::InputInject::NAME,
        reason: "a semantics action takes an element; a point takes input",
    }
}

/// Queue `script` in `ctx`'s window through `through`; the injection answers `reply`.
fn inject(
    ctx: &AttemptContext<'_>,
    through: InputThrough,
    reply: &ReplySender<ActOutcome>,
    element: Option<ElementRef>,
    script: Script,
    snapshot: Snapshot,
) -> Attempt {
    let before = match agent::tree_before(ctx.state, ctx.window, snapshot) {
        Ok(before) => before,
        Err(error) => return answer(reply, Err(error)),
    };
    let injecting = Injecting {
        through,
        script,
        element,
        snapshot,
        before,
        trail: None,
        deadline: Some(ctx.deadline),
        follows: None,
        value_of: None,
    };
    // Past here only the platform's wake runs, before anything is queued.
    ctx.if_panics.set(AgentError::Panicked);
    ctx.runtime
        .queue_injection(ctx.state, injecting, reply.clone());
    Attempt::Done
}

/// How long a window that draws has for the frame that takes an action's reading, before the action
/// is answered without it. Far past a frame of any display: it is for a window hidden meanwhile.
const FRAME_COMES_WITHIN: Duration = Duration::from_secs(1);

/// Do on `element` what `asked` says through the path an assistive technology's action takes, and
/// answer `reply` with what it ran, once the reading it owes is taken.
fn semantic_act(
    ctx: &mut AttemptContext<'_>,
    reply: &ReplySender<ActOutcome>,
    element: ElementRef,
    asked: &ActParams,
    snapshot: Snapshot,
) -> Attempt {
    ctx.if_panics.set(AgentError::ResolvePanicked {
        element: element.element,
    });
    let issued = match asked.target {
        Target::Element(element) => agent::was_issued(ctx.state, element.element),
        // The element comes from the tree the action runs on.
        _ => true,
    };
    let request = asked.clone().request(element.element);
    match agent::act(
        ctx.state,
        ctx.window,
        &request,
        snapshot,
        issued,
        ctx.if_panics,
    ) {
        Ok(ServeOutcome::Answered(outcome)) => answer(reply, Ok(outcome)),
        Ok(ServeOutcome::Reading(owed)) => {
            // The reading is owed once the effect settled; the reply waits with it. The action
            // has run, so the time left to find its element says nothing of this wait. A window that
            // draws no frame answers without the reading at once. One that draws takes it at its
            // next frame, which an owner turn may come before (on iOS every wake is one), and
            // answers without it only if it stops drawing.
            let answer_by = if ctx.runtime.draws_agent_frames(ctx.state) {
                ctx.now.checked_add(FRAME_COMES_WITHIN).unwrap_or(ctx.now)
            } else {
                ctx.now
            };
            ctx.runtime.park_act_read(
                ctx.state,
                owed,
                ctx.lease,
                Some(answer_by),
                reply.clone(),
                ctx.caught,
            );
            Attempt::Done
        }
        // A window that was just opened has its tree at its first frame.
        Err(error @ AgentError::NoTreeYet) => not_yet(ctx, reply, error),
        Err(error) => answer(reply, Err(error)),
    }
}

/// The tap that gives what `aim` lands on the focus, with the window's primary pointer.
pub(super) fn focusing_tap(ctx: &AttemptContext<'_>, aim: Aim) -> Result<Script, AgentError> {
    ComposedGesture::Tap(PointerButton::Primary)
        .sequence(aim, None, &WindowGestures::of(ctx.state))
        .and_then(|tap| agent_input::lower(&tap))
}

/// Give `element` focus through its semantics action, reading nothing back. Answers whether the
/// element took it.
pub(super) fn focus_by_action(
    ctx: &AttemptContext<'_>,
    element: ElementRef,
) -> Result<bool, AgentError> {
    ctx.if_panics.set(AgentError::ResolvePanicked {
        element: element.element,
    });
    let request = ActionRequest::new(element.element, ActionName::Focus);
    let serve_outcome = agent::act(
        ctx.state,
        ctx.window,
        &request,
        Snapshot::None,
        true,
        ctx.if_panics,
    )?;
    Ok(!matches!(
        serve_outcome,
        ServeOutcome::Answered(outcome) if outcome.effect.kind == EffectKind::Declined
    ))
}

/// The paths in the application a gesture has a form on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Forms {
    /// Synthetic input alone.
    Synthetic,
    /// Synthetic input, and a semantics action that does the same.
    Both,
    /// A semantics action alone.
    Semantic,
}

/// Whether a gesture with `forms` takes the semantic path under `options`: the path the call
/// names, synthetic when it names none, and the other path in place of one the gesture has no
/// form on unless the call requires it. Every gesture the agent answers is asked this before it
/// is held.
///
/// # Errors
///
/// `not_supported` for the `os` path, which the driver composes with its lane, and for a path the
/// call requires and the gesture has no form on.
pub(super) fn takes_semantic_path(
    options: &GestureOptions,
    forms: Forms,
) -> Result<bool, AgentError> {
    let policy = options.via.unwrap_or_default();
    let (synthetic, semantic) = match forms {
        Forms::Synthetic => (true, false),
        Forms::Both => (true, true),
        Forms::Semantic => (false, true),
    };
    match policy.prefer {
        InputPath::Synthetic if synthetic => Ok(false),
        InputPath::Semantic if semantic => Ok(true),
        InputPath::Synthetic if !policy.require => Ok(true),
        InputPath::Semantic if !policy.require => Ok(false),
        InputPath::Synthetic => Err(AgentError::NotSupported {
            capability: "synthetic_input",
            reason: "this gesture has no synthetic input that does the same",
        }),
        InputPath::Semantic => Err(AgentError::NotSupported {
            capability: "semantic_input",
            reason: "this gesture has no semantics action that does the same",
        }),
        _ => Err(AgentError::NotSupported {
            capability: "os_input",
            reason: "the os path is composed by the driver with its lane, not in the app",
        }),
    }
}

/// When an act asked at the presentation's `now` with `options` gives up.
pub(super) fn deadline_of(now: web_time::Instant, options: &GestureOptions) -> web_time::Instant {
    let timeout = Duration::from_millis(options.effective_timeout_ms());
    now.checked_add(timeout).unwrap_or(now)
}

/// A gesture as the call asks it, to be held.
struct GestureRequest<'p> {
    target: &'p Target,
    to: Option<&'p Target>,
    options: &'p GestureOptions,
    perform: Perform,
    /// What the gesture's target must pass, `force` aside.
    checks: Checks,
}

/// Hold the gesture `gesture_request` in `ctx`'s window.
fn hold_gesture<K>(
    ctx: &mut ServeContext<'_, ActOutcome, K>,
    gesture_request: GestureRequest<'_>,
) -> Answer<ActOutcome> {
    let GestureRequest {
        target,
        to,
        options,
        perform,
        checks,
    } = gesture_request;
    let target = match GestureTarget::try_new(target, ctx.window) {
        Ok(target) => target,
        Err(error) => return Answer::Now(Err(error)),
    };
    let to = match to
        .map(|to| GestureTarget::try_new(to, ctx.window))
        .transpose()
    {
        Ok(to) => to,
        Err(error) => return Answer::Now(Err(error)),
    };
    let checks = if options.force {
        Checks::Attached
    } else {
        checks
    };
    let act = GestureAct {
        target,
        to,
        checks,
        perform,
        snapshot: options.snapshot,
    };
    let deadline = deadline_of(ctx.state.clock().now(), options);
    let lease = ctx.lease;
    let held = HeldAct::new(deadline, lease, Holding::Gesture(act), ctx.park());
    ctx.runtime
        .hold_act(ctx.state, held, &ctx.if_panics, &mut ctx.caught);
    Answer::Later
}

/// Hold a gesture whose input is composed from where it lands and that no semantics action does.
fn hold_input(
    ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
    target: &Target,
    to: Option<&Target>,
    options: &GestureOptions,
    composed_gesture: ComposedGesture,
) -> Answer<ActOutcome> {
    if let Err(error) = takes_semantic_path(options, Forms::Synthetic) {
        return Answer::Now(Err(error));
    }
    hold_gesture(
        ctx,
        GestureRequest {
            target,
            to,
            options,
            perform: Perform::Input(composed_gesture, ctx.held.through()),
            checks: Checks::All,
        },
    )
}

/// A gesture's answer records the element it acted on, as an act's does.
macro_rules! records_its_element {
    () => {
        fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
            record_issued_outcome(outcome, issued);
        }
    };
}

impl Serve for method::ElementTap {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: TapParams,
    ) -> Answer<ActOutcome> {
        let invoke = gestures::tap_action(params.button);
        let target = match GestureTarget::try_new(&params.target, ctx.window) {
            Ok(target) => target,
            Err(error) => return Answer::Now(Err(error)),
        };
        let forms = if invoke.is_some() && !target.is_point() {
            Forms::Both
        } else {
            Forms::Synthetic
        };
        let semantic = match takes_semantic_path(&params.options, forms) {
            Ok(semantic) => semantic,
            Err(error) => return Answer::Now(Err(error)),
        };
        let perform = match invoke {
            Some(action) if semantic => {
                Perform::Semantic(Box::new(ActParams::new(params.target.clone(), action)))
            }
            _ => Perform::Input(ComposedGesture::Tap(params.button), ctx.held.through()),
        };
        hold_gesture(
            ctx,
            GestureRequest {
                target: &params.target,
                to: None,
                options: &params.options,
                perform,
                checks: Checks::All,
            },
        )
    }
}

impl Serve for method::ElementDoubleTap {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: TapParams,
    ) -> Answer<ActOutcome> {
        let composed_gesture = ComposedGesture::DoubleTap(params.button);
        hold_input(ctx, &params.target, None, &params.options, composed_gesture)
    }
}

impl Serve for method::ElementLongPress {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: LongPressParams,
    ) -> Answer<ActOutcome> {
        let composed_gesture = ComposedGesture::LongPress(params.duration_ms);
        hold_input(ctx, &params.target, None, &params.options, composed_gesture)
    }
}

impl Serve for method::ElementDragTo {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: DragParams,
    ) -> Answer<ActOutcome> {
        hold_input(
            ctx,
            &params.target,
            Some(&params.to),
            &params.options,
            ComposedGesture::Drag,
        )
    }
}

/// Serve `element.swipe` (`fling` false) or `element.fling`.
fn serve_stroke(
    ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
    params: &SwipeParams,
    fling: bool,
) -> Answer<ActOutcome> {
    let composed_gesture = ComposedGesture::Swipe {
        direction: params.direction,
        distance: params.distance,
        velocity: params.velocity,
        fling,
    };
    hold_input(ctx, &params.target, None, &params.options, composed_gesture)
}

impl Serve for method::ElementSwipe {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: SwipeParams,
    ) -> Answer<ActOutcome> {
        serve_stroke(ctx, &params, false)
    }
}

impl Serve for method::ElementFling {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: SwipeParams,
    ) -> Answer<ActOutcome> {
        serve_stroke(ctx, &params, true)
    }
}

impl Serve for method::ElementPinch {
    type Hold = hold::Input;

    records_its_element!();

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: PinchParams,
    ) -> Answer<ActOutcome> {
        let composed_gesture = ComposedGesture::Pinch(params.scale);
        hold_input(ctx, &params.target, None, &params.options, composed_gesture)
    }
}

impl Serve for method::ElementScrollIntoView {
    type Hold = hold::Nothing;

    records_its_element!();

    /// The semantics action that scrolls each scrollable ancestor, once the target is attached:
    /// it need not be actionable, since it may be out of view.
    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome>,
        params: ScrollIntoViewParams,
    ) -> Answer<ActOutcome> {
        if matches!(params.target, Target::Point { .. }) {
            return Answer::Now(Err(AgentError::InvalidArgument {
                reason: "a point names no element to scroll into view",
            }));
        }
        if let Err(error) = takes_semantic_path(&params.options, Forms::Semantic) {
            return Answer::Now(Err(error));
        }
        let shown = ActParams::new(params.target.clone(), ActionName::ScrollIntoView);
        hold_gesture(
            ctx,
            GestureRequest {
                target: &params.target,
                to: None,
                options: &params.options,
                perform: Perform::Semantic(Box::new(shown)),
                checks: Checks::Attached,
            },
        )
    }
}

impl Serve for method::ElementPerformAction {
    type Hold = hold::Nothing;

    records_its_element!();

    /// What an assistive technology asks of an element, once the tree has it: it need not be actionable.
    fn serve(ctx: &mut ServeContext<'_, ActOutcome>, params: ActParams) -> Answer<ActOutcome> {
        if matches!(params.target, Target::Point { .. }) {
            return Answer::Now(Err(names_no_element()));
        }
        let mut options = GestureOptions::default().snapshot(params.snapshot);
        options.timeout_ms = params.timeout_ms;
        hold_gesture(
            ctx,
            GestureRequest {
                target: &params.target.clone(),
                to: None,
                options: &options,
                perform: Perform::Semantic(Box::new(params)),
                checks: Checks::Attached,
            },
        )
    }
}

/// The protocol's name for a pointer `kind` a composed gesture plays with.
fn device_of(kind: PointerKind) -> PointerDevice {
    match kind {
        PointerKind::Touch => PointerDevice::Touch,
        PointerKind::Pen { .. } => PointerDevice::Pen,
        _ => PointerDevice::Mouse,
    }
}
