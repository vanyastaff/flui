//! How the owner answers the protocol's window methods (ADR-0238 §1): one [`Serve`] impl per
//! method, or one [`Annotate`] impl per method that only annotates, and one place,
//! [`UiRuntime::serve_lease_call`], that runs any of them through the lease they were asked through.
//!
//! Every call reaches the owner as one [`WindowCall`](flui_view::__runtime::WindowCall) in one
//! command. What every method needs around its own work is written once, in `dispatch`: the
//! presentation looked up, a panic contained and answered before it continues, the request counted
//! as invoked or stale, the answer's element handles recorded, and an error turned into the
//! protocol's error object with the handle it is about. The dispatch is generated from the
//! protocol's table ([`flui_protocol::for_each_window_method!`]), so a window method the table gains
//! does not compile here until it has an impl: one that answers it, or one in `not_answered!` that
//! refuses it `not_supported`.
//!
//! # What a handler may leave
//!
//! The table names the one kind of hold a method plays through, sets or makes (ADR-0421 §3). Its
//! handler is given that hold of the call's lease as [`Held`], and [`Held`] of [`hold::Nothing`] where
//! the method leaves nothing: the dispatch compiles only when the kind the handler asks for is the
//! one the table names.
//!
//! # Annotations
//!
//! A method whose effect is [`MethodEffect::Annotates`](method::MethodEffect::Annotates) changes
//! only what the development tools draw over the window, and an observer may call it (ADR-0395), so
//! it must reach nothing else. Its row is dispatched to [`Annotate`], whose handler is given the
//! presentation's [`Annotations`] (the build status and the debug overlays asked for) and its
//! parameters, never a [`ServeContext`], the runtime or the presentation. The dispatch of the other
//! methods does not build for an annotating one (an assertion evaluated when it is instantiated, so
//! `cargo build` reports it and `cargo check` does not), so a [`Serve`] impl of one is never run.
//! The answer is sent before the frame the change owes is requested, under the same containment and
//! stale-presentation rules as every other method.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::DebugOverlays;
use flui_foundation::geometry::{DeviceRect, Size};
use flui_foundation::panic::FirstPanic;
use flui_protocol::method::{self, Method, WindowMethod};
use flui_protocol::{
    act::ActOutcome, act::ActParams, act::ActionabilityParams, clock::ClockParams,
    clock::ClockState, events::AnnouncementJournal, events::AnnouncementsParams,
    geometry::LogicalInsets, geometry::LogicalRect, geometry::LogicalSize, input::InputParams,
    input::InputPath, input::Journal, input::JournalParams, input::Released,
    inspect::InspectParams, inspect::InspectReading, locator::DerivedLocator,
    locator::LocateParams, locator::Locator, locator::LocatorParams, locator::Matches,
    locator::Target, log::LogJournal, log::LogParams, overlay::BuildState,
    overlay::BuildStatusParams, overlay::DebugOverlaysParams, session::ClientRole, session::Empty,
    session::Placement, session::WindowParams, tree::ReadParams, tree::Tree, tree::WindowId,
    wait::Condition, wait::FramesParams, wait::SettledParams, wait::WaitOutcome, wait::WaitParams,
    window::CaptureSource, window::Environment, window::Pixels, window::Screenshot,
    window::ScreenshotParams,
};
use flui_view::__runtime::LeaseId;

mod dispatch;

pub(super) use dispatch::Dispatching;
pub(crate) use dispatch::window_answers;

use super::UiRuntime;
use super::agent::{
    self, AgentError, IssuedHandles, ReplySender, Served, record_issued, record_issued_matches,
    record_issued_outcome, record_issued_wait, send_reply,
};
use super::agent_environment;
use super::agent_input;
use super::agent_inspect::InspectTarget;
use super::agent_journal;
use super::agent_lease::{Held, Kind, hold};
use super::agent_log;
use crate::build_overlay::UnknownBuildState;
use crate::presentation::PresentationState;

/// What serving a request came to.
pub(super) enum Answer<T> {
    /// The answer, sent at this drain.
    Now(Result<T, AgentError>),
    /// The handler kept the reply ([`ServeContext::park`]) and answers later.
    Later,
}

/// What a panic while serving answers, as far as serving has got. A step that runs app code
/// sets it before it runs.
pub(super) struct PanicAnswer(RefCell<AgentError>);

impl PanicAnswer {
    /// A panic answers `failure` until it is [set](Self::set) again.
    pub(super) fn new(failure: AgentError) -> Self {
        Self(RefCell::new(failure))
    }

    /// What a panic answers now.
    pub(super) fn into_failure(self) -> AgentError {
        self.0.into_inner()
    }

    /// A panic from here on answers `failure`.
    pub(super) fn set(&self, failure: AgentError) {
        *self.0.borrow_mut() = failure;
    }

    fn take(&self) -> AgentError {
        self.0.replace(AgentError::Panicked)
    }
}

/// What a handler serves one request with. Owner thread only.
pub(super) struct ServeContext<'a, T, K = hold::Nothing> {
    pub(super) runtime: &'a UiRuntime,
    pub(super) state: &'a PresentationState,
    pub(super) window: WindowId,
    reply: ReplySender<T>,
    /// The presentation's record of the element handles its answers reported.
    issued: Rc<RefCell<IssuedHandles>>,
    /// What a panic answers.
    pub(super) if_panics: PanicAnswer,
    /// A panic a step caught and handed back instead of unwinding (the hit-test's): the first
    /// failure, resumed once the request is answered.
    pub(super) caught: FirstPanic,
    /// The hold its row names, of the lease the call was asked through, and no other of it.
    pub(super) held: Held<'a, K>,
    /// That lease, whose end answers what the call parks. It opens no hold: a [`Held`] is made by
    /// the dispatch alone.
    pub(super) lease: LeaseId,
    /// The role the lease was opened in.
    pub(super) role: ClientRole,
    /// The owner's frame is woken once the answer is sent.
    wake_after: bool,
}

impl<T, K> ServeContext<'_, T, K> {
    /// The reply, for a handler that answers later. The context keeps a clone, so a panic
    /// after this still answers; the first answer sent is the one taken.
    pub(super) fn park(&self) -> ReplySender<T> {
        self.reply.clone()
    }

    /// Whether an answer of this presentation reported `element`.
    pub(super) fn was_issued(&self, element: flui_protocol::tree::ElementId) -> bool {
        self.issued.borrow().was_issued(element)
    }

    /// Wake the owner's frame once the answer is sent: the wake reaches the platform, user code,
    /// which must not stand between the request and its answer.
    pub(super) fn wake_frame_after(&mut self) {
        self.wake_after = true;
    }
}

/// How the owner answers a window method.
pub(super) trait Serve: WindowMethod {
    /// The kind of hold the row leaves, plays through, sets or makes, as the table names it: the
    /// dispatch compiles for no other (ADR-0421 §3).
    type Hold: Kind;

    /// Whether this build's windows answer it. A method in `not_answered!` does not.
    const ANSWERS: bool = true;

    /// Whether the window answers it while a dialog of the window is open (ADR-0558 §3): one that
    /// changes the application does not, as the system keeps a person from the window, but for one that sets or lets
    /// go of a hold.
    const UNDER_A_DIALOG: bool = !<Self as Method>::EFFECT.changes_app()
        || matches!(<Self as Method>::LEAVES, method::Leaves::Touches(_));

    /// Records the element handles an answer reports.
    fn record(_output: &Self::Output, _issued: &mut IssuedHandles) {}

    /// Serve `params` in `ctx`'s presentation.
    fn serve(
        ctx: &mut ServeContext<'_, Self::Output, Self::Hold>,
        params: Self::Params,
    ) -> Answer<Self::Output>;
}

/// How the owner answers a window method that only annotates the window
/// ([`MethodEffect::Annotates`](method::MethodEffect::Annotates)): from the presentation's annotations alone (module docs,
/// "Annotations").
pub(super) trait Annotate: WindowMethod {
    /// The kind of hold the row leaves, as the table names it: the dispatch compiles for no other.
    type Hold: Kind;

    /// Applies `params` to `annotations`: the answer, and whether what the window draws
    /// changed.
    fn annotate(
        annotations: Annotations<'_, Self::Hold>,
        params: Self::Params,
    ) -> Result<(Self::Output, bool), AgentError>;
}

/// What the development tools draw over one window, and nothing else of it.
pub(super) struct Annotations<'a, K> {
    presentation: &'a PresentationState,
    /// The hold the row names, of the lease the call was asked through.
    held: Held<'a, K>,
}

impl Annotations<'_, hold::Overlay> {
    /// Shows `state` as the build status, the latest report whichever lease reported before; the
    /// lease whose report it is clears it when it ends (ADR-0421 §1). Whether what the window draws
    /// changed.
    fn report(&self, state: BuildState) -> Result<bool, UnknownBuildState> {
        let banner = &self.presentation.build_banner;
        let changed = banner.report(state)?;
        self.held.show(banner.is_shown());
        Ok(changed)
    }
}

impl<K> Annotations<'_, K> {
    /// Asks the raster side for `overlays` over the window's frames; whether they changed.
    fn set_debug_overlays(&self, overlays: DebugOverlays) -> bool {
        let changed = self.presentation.debug_overlays() != overlays;
        if changed {
            self.presentation.set_debug_overlays(overlays);
        }
        changed
    }
}

impl Annotate for method::OverlayShowBuildStatus {
    type Hold = hold::Overlay;

    /// Shows the report; `Succeeded` clears what is shown. A report the window refuses changes
    /// nothing.
    fn annotate(
        annotations: Annotations<'_, Self::Hold>,
        params: BuildStatusParams,
    ) -> Result<(Empty, bool), AgentError> {
        match annotations.report(params.state) {
            Ok(changed) => Ok((Empty::default(), changed)),
            Err(UnknownBuildState) => Err(AgentError::InvalidArgument {
                reason: "this app's windows do not know that build state",
            }),
        }
    }
}

impl Annotate for method::OverlaySetDebugOverlays {
    type Hold = hold::Nothing;

    /// Draws exactly the overlays whose flag is set, and none of the others.
    fn annotate(
        annotations: Annotations<'_, Self::Hold>,
        params: DebugOverlaysParams,
    ) -> Result<(Empty, bool), AgentError> {
        let flags = [
            (params.damage, DebugOverlays::DAMAGE),
            (params.recorded, DebugOverlays::RECORDED),
            (params.layer_bounds, DebugOverlays::LAYER_BOUNDS),
        ];
        let overlays = flags
            .into_iter()
            .filter(|(wanted, _)| *wanted)
            .fold(DebugOverlays::NONE, |shown, (_, overlay)| {
                shown.union(overlay)
            });
        Ok((Empty::default(), annotations.set_debug_overlays(overlays)))
    }
}

/// Window methods this build's windows do not answer yet: each answers `not_supported`, naming
/// itself. The list only shrinks, as each gains an impl that answers it.
macro_rules! not_answered {
    ($($ty:ident),+ $(,)?) => {$(
        impl Serve for method::$ty {
            type Hold = hold::Nothing;

            const ANSWERS: bool = false;

            fn serve(_: &mut ServeContext<'_, Self::Output>, _: Self::Params) -> Answer<Self::Output> {
                Answer::Now(Err(AgentError::NotSupported {
                    capability: Self::NAME,
                    reason: "this app's windows do not answer it yet",
                }))
            }
        }
    )+};
}

not_answered!(WindowRenderedScreenshot,);

impl Serve for method::WindowScreenshot {
    type Hold = hold::Nothing;

    /// Copies the window's retained working image without drawing a frame,
    /// converting to 8-bit sRGB RGBA and answering with
    /// [`CaptureSource::Presented`] (ADR-0472 §4). Hosts that draw no pixels
    /// (headless) install no snapshot handler and keep answering
    /// `not_supported`.
    fn serve(
        ctx: &mut ServeContext<'_, Screenshot>,
        params: ScreenshotParams,
    ) -> Answer<Screenshot> {
        let Some(handler) = ctx.runtime.window_snapshot.clone() else {
            return Answer::Now(Err(AgentError::NotSupported {
                capability: Self::NAME,
                reason: "this host draws no pixels",
            }));
        };
        let media = ctx.state.media_query.snapshot();
        let scale = media.device_pixel_ratio;
        let captured = params
            .region
            .map(|asked| captured_region(asked, media.size, scale))
            .transpose();
        let (region, device_region) = match captured {
            Ok(captured) => captured.unzip(),
            Err(refused) => return Answer::Now(Err(refused)),
        };
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: ctx.runtime.id(),
            presentation_id: ctx.state.id(),
        };
        let reply = ctx.park();
        handler(
            address,
            device_region,
            Box::new(move |answer| {
                let outcome = match answer {
                    crate::snapshot::WindowSnapshotAnswer::Pixels(pixels) => {
                        match pixels.to_rgba8_srgb() {
                            Some(srgb_bytes) => {
                                let screenshot = Screenshot::new(
                                    CaptureSource::Presented,
                                    pixels.width,
                                    pixels.height,
                                    scale,
                                    Pixels::rgba8(srgb_bytes),
                                )
                                .frame(Some(pixels.frame_epoch))
                                .region(region);
                                Ok(screenshot)
                            }
                            None => Err(AgentError::SnapshotGone {
                                reason: "unsupported snapshot pixel format",
                            }),
                        }
                    }
                    crate::snapshot::WindowSnapshotAnswer::Refused(refusal) => Err(match refusal {
                        crate::snapshot::WindowSnapshotRefusal::NoImage => {
                            AgentError::SnapshotGone {
                                reason: "the window is covered or hidden and kept no picture, or a plugin draws it",
                            }
                        }
                        crate::snapshot::WindowSnapshotRefusal::DeviceLost => {
                            AgentError::SnapshotGone {
                                reason: "GPU device lost",
                            }
                        }
                        crate::snapshot::WindowSnapshotRefusal::SlotGone => {
                            AgentError::SnapshotGone {
                                reason: "window slot is gone",
                            }
                        }
                        crate::snapshot::WindowSnapshotRefusal::TimedOut => {
                            AgentError::SnapshotTimedOut
                        }
                        crate::snapshot::WindowSnapshotRefusal::Busy => AgentError::SnapshotBusy,
                        crate::snapshot::WindowSnapshotRefusal::TooLarge => {
                            AgentError::InvalidArgument {
                                reason: "requested snapshot exceeds maximum size",
                            }
                        }
                    }),
                };
                send_reply(&reply, None, outcome);
            }),
        );
        Answer::Later
    }
}

/// The part of `asked` inside a window of `size` logical pixels, and the device pixels it covers
/// at `scale`: a capture says which region it holds, so a pixel of one that reached past the
/// window's edge is still found in the window.
fn captured_region(
    asked: LogicalRect,
    size: Size,
    scale: f64,
) -> Result<(LogicalRect, DeviceRect), AgentError> {
    let edges = [asked.x, asked.y, asked.width, asked.height];
    if !edges.iter().all(|edge| edge.is_finite()) || asked.width <= 0.0 || asked.height <= 0.0 {
        return Err(AgentError::InvalidArgument {
            reason: "screenshot region has zero area or non-finite bounds",
        });
    }
    let (right, bottom) = (asked.x + asked.width, asked.y + asked.height);
    let inside = asked.x >= 0.0 && asked.y >= 0.0 && right <= size.width && bottom <= size.height;
    let part = if inside {
        // As it was asked for: a width found again from its edges can differ in its last digit.
        asked
    } else {
        let (left, top) = (asked.x.max(0.0), asked.y.max(0.0));
        LogicalRect::new(
            left,
            top,
            right.min(size.width) - left,
            bottom.min(size.height) - top,
        )
    };
    let device = logical_to_device_region(part, scale).ok_or(AgentError::InvalidArgument {
        reason: "screenshot region lies outside the window",
    })?;
    Ok((part, device))
}

/// Converts a logical screenshot region to device pixels at `scale`, rounded
/// out (`floor` for origin, `ceil` for far edge), returning `None` for
/// non-finite or zero-area regions (ADR-0472 §4).
#[expect(
    clippy::cast_possible_truncation,
    reason = "finite device coordinates clamped into i32 range"
)]
fn logical_to_device_region(logical: LogicalRect, scale: f64) -> Option<DeviceRect> {
    if !scale.is_finite()
        || scale <= 0.0
        || !logical.x.is_finite()
        || !logical.y.is_finite()
        || !logical.width.is_finite()
        || !logical.height.is_finite()
        || logical.width <= 0.0
        || logical.height <= 0.0
    {
        return None;
    }
    let left = (logical.x * scale).floor();
    let top = (logical.y * scale).floor();
    let right = ((logical.x + logical.width) * scale).ceil();
    let bottom = ((logical.y + logical.height) * scale).ceil();
    if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
        return None;
    }
    let min_i = f64::from(i32::MIN);
    let max_i = f64::from(i32::MAX);
    if left < min_i || top < min_i || right > max_i || bottom > max_i {
        return None;
    }
    let min_x = left as i32;
    let min_y = top as i32;
    let max_x = right as i32;
    let max_y = bottom as i32;
    let width = max_x.checked_sub(min_x)?;
    let height = max_y.checked_sub(min_y)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(DeviceRect::from_min_max(
        flui_foundation::geometry::Point::new(min_x, min_y),
        flui_foundation::geometry::Point::new(max_x, max_y),
    ))
}

impl Serve for method::WindowEnvironment {
    type Hold = hold::Nothing;

    fn serve(ctx: &mut ServeContext<'_, Environment>, _: WindowParams) -> Answer<Environment> {
        Answer::Now(agent_environment::read(ctx.runtime, ctx.state, ctx.window))
    }
}

impl Serve for method::WindowPlacement {
    type Hold = hold::Nothing;

    /// The surface's logical size, scale and safe area as the presentation's root media query
    /// holds them, and whether the window is shown and focused as the host last reported. Where
    /// the surface sits on screen is the platform's to say, which this runtime is not told, so
    /// `position` is left out: an OS lane locates the window itself.
    fn serve(ctx: &mut ServeContext<'_, Placement>, _: WindowParams) -> Answer<Placement> {
        let media = ctx.state.media_query.snapshot();
        let size = LogicalSize::new(media.size.width, media.size.height);
        let safe = media.view_padding;
        let placement = Placement::new(ctx.window, size, media.device_pixel_ratio)
            .visible(ctx.state.window_visible.get())
            .focused(ctx.state.window_focused.get())
            .safe_area(LogicalInsets::new(
                safe.top,
                safe.right,
                safe.bottom,
                safe.left,
            ));
        Answer::Now(Ok(placement))
    }
}

impl Serve for method::WindowSnapshot {
    type Hold = hold::Nothing;

    fn record(tree: &Tree, issued: &mut IssuedHandles) {
        record_issued(tree, issued);
    }

    fn serve(ctx: &mut ServeContext<'_, Tree>, params: ReadParams) -> Answer<Tree> {
        let query = params.query;
        let issued = query.root.is_none_or(|root| ctx.was_issued(root));
        Answer::Now(agent::read_tree(ctx.state, ctx.window, &query, issued))
    }
}

impl Serve for method::InputInject {
    type Hold = hold::Input;

    fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
        record_issued_outcome(outcome, issued);
    }

    /// Plays the actions through the call's lease, one tick per frame boundary, and answers once
    /// a frame has passed since the last one, with the reading the call asks for.
    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: InputParams,
    ) -> Answer<ActOutcome> {
        let through = ctx.held.through();
        if params
            .via
            .is_some_and(|via| via.require && via.prefer != InputPath::Synthetic)
        {
            return Answer::Now(Err(AgentError::InvalidArgument {
                reason: "input.inject is synthetic input; another path is input.perform_actions's",
            }));
        }
        let script = match agent_input::lower(&params.actions) {
            Ok(script) => script,
            Err(error) => return Answer::Now(Err(error)),
        };
        let before = match agent::tree_before(ctx.state, ctx.window, params.snapshot) {
            Ok(before) => before,
            Err(error) => return Answer::Now(Err(error)),
        };
        let injecting = agent_input::Injecting {
            through,
            script,
            element: None,
            snapshot: params.snapshot,
            before,
            trail: None,
            deadline: None,
            follows: None,
            value_of: None,
        };
        ctx.runtime
            .queue_injection(ctx.state, injecting, ctx.park());
        Answer::Later
    }
}

impl Serve for method::InputReleaseActions {
    type Hold = hold::Input;

    /// Lets go what the call's lease holds once the work queued before it has run.
    fn serve(
        ctx: &mut ServeContext<'_, Released, hold::Input>,
        _: WindowParams,
    ) -> Answer<Released> {
        let through = ctx.held.through();
        ctx.runtime.queue_release(ctx.state, through, ctx.park());
        Answer::Later
    }
}

impl Serve for method::ElementLocate {
    type Hold = hold::Nothing;

    fn record(matches: &Matches, issued: &mut IssuedHandles) {
        record_issued_matches(matches, issued);
    }

    fn serve(ctx: &mut ServeContext<'_, Matches>, params: LocateParams) -> Answer<Matches> {
        Answer::Now(agent::locate(ctx.state, ctx.window, &params))
    }
}

impl Serve for method::ElementLocator {
    type Hold = hold::Nothing;

    fn serve(
        ctx: &mut ServeContext<'_, DerivedLocator>,
        params: LocatorParams,
    ) -> Answer<DerivedLocator> {
        let issued = ctx.was_issued(params.element.element);
        Answer::Now(agent::derive_locator(
            ctx.state,
            ctx.window,
            params.element,
            issued,
        ))
    }
}

/// How long a window that draws has for the frame that takes an action's reading, before the action
/// is answered without it. Far past a frame of any display: it is for a window hidden meanwhile.
const FRAME_COMES_WITHIN: Duration = Duration::from_secs(1);

impl Serve for method::ElementPerformAction {
    type Hold = hold::Nothing;

    fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
        record_issued_outcome(outcome, issued);
    }

    /// The target is resolved and the action run in this one turn, so the element acted on is
    /// the one the locator matched on the tree the action starts on.
    fn serve(ctx: &mut ServeContext<'_, ActOutcome>, params: ActParams) -> Answer<ActOutcome> {
        let (element, issued) = match &params.target {
            Target::Element(element) => (element.element, ctx.was_issued(element.element)),
            // The element comes from the tree the action runs on.
            Target::Locator(locator) => match resolve(ctx, locator) {
                Ok(element) => (element, true),
                Err(error) => return Answer::Now(Err(error)),
            },
            Target::Point { .. } => {
                return Answer::Now(Err(AgentError::NotSupported {
                    capability: method::InputInject::NAME,
                    reason: "a semantics action takes an element or a locator; a point takes input",
                }));
            }
            _ => {
                return Answer::Now(Err(AgentError::InvalidArgument {
                    reason: "this app's agent does not know that kind of target",
                }));
            }
        };
        let snapshot = params.snapshot;
        let request = params.request(element);
        ctx.if_panics.set(AgentError::ResolvePanicked { element });
        let served = agent::act(
            ctx.state,
            ctx.window,
            &request,
            snapshot,
            issued,
            &ctx.if_panics,
        );
        match served {
            Ok(Served::Answered(outcome)) => Answer::Now(Ok(outcome)),
            Ok(Served::Reading(owed)) => {
                // The reading is owed once the effect settled; the reply waits with it.
                let reply = ctx.park();
                let (runtime, state) = (ctx.runtime, ctx.state);
                // The action has run. A window that draws no frame answers without the reading a
                // frame's time from now, so an action on a hidden window is not left unanswered.
                // One that draws takes it at its next frame, which an owner turn may come before
                // (on iOS every wake is one), and answers without it only if it stops drawing.
                let now = state.clock().now();
                let answer_by = if runtime.draws_agent_frames(state) {
                    now.checked_add(FRAME_COMES_WITHIN).unwrap_or(now)
                } else {
                    now
                };
                let owed_until = Some(answer_by);
                runtime.park_act_read(state, owed, ctx.lease, owed_until, reply, &mut ctx.caught);
                Answer::Later
            }
            Err(error) => Answer::Now(Err(error)),
        }
    }
}

/// The one element `locator` matches in `ctx`'s tree now, as its pick says.
fn resolve<T>(
    ctx: &ServeContext<'_, T>,
    locator: &Locator,
) -> Result<flui_protocol::tree::ElementId, AgentError> {
    agent::resolve(ctx.state, ctx.window, locator)
}

impl Serve for method::ElementActionability {
    type Hold = hold::Nothing;

    fn serve(
        ctx: &mut ServeContext<'_, flui_protocol::act::Actionability>,
        params: ActionabilityParams,
    ) -> Answer<flui_protocol::act::Actionability> {
        let element = params.element.element;
        ctx.if_panics.set(AgentError::ResolvePanicked { element });
        Answer::Now(
            agent::actionability(ctx.state, ctx.window, &params, &mut ctx.caught)
                .map(|read| read.reading.facts),
        )
    }
}

impl Serve for method::WaitUntil {
    type Hold = hold::Nothing;

    fn record(outcome: &WaitOutcome, issued: &mut IssuedHandles) {
        record_issued_wait(outcome, issued);
    }

    /// It answers itself: now if the condition holds without reading settledness, else after a
    /// frame or turn that makes it hold, or from the host's list after a turn (settledness, its
    /// deadline, the idle end).
    fn serve(ctx: &mut ServeContext<'_, WaitOutcome>, params: WaitParams) -> Answer<WaitOutcome> {
        if let Some(refused) =
            super::agent_events::refuse_awaited_events(ctx.window, &params.condition)
        {
            return Answer::Now(Err(refused));
        }
        ctx.if_panics.set(AgentError::Malformed);
        ctx.runtime
            .park_agent_wait(ctx.state, params, ctx.lease, ctx.park(), &ctx.if_panics);
        Answer::Later
    }
}

impl Serve for method::WaitSettled {
    type Hold = hold::Nothing;

    fn record(outcome: &WaitOutcome, issued: &mut IssuedHandles) {
        record_issued_wait(outcome, issued);
    }

    /// The wait `Condition::Settled`, with the method's timeout: answered from the host's list
    /// after its turn (ADR-0400 §3).
    fn serve(
        ctx: &mut ServeContext<'_, WaitOutcome>,
        params: SettledParams,
    ) -> Answer<WaitOutcome> {
        let mut wait = WaitParams::new(ctx.window, Condition::Settled);
        wait.timeout_ms = params.timeout_ms;
        ctx.if_panics.set(AgentError::Malformed);
        ctx.runtime
            .park_agent_wait(ctx.state, wait, ctx.lease, ctx.park(), &ctx.if_panics);
        Answer::Later
    }
}

impl Serve for method::WaitFrames {
    type Hold = hold::Nothing;

    fn record(outcome: &WaitOutcome, issued: &mut IssuedHandles) {
        record_issued_wait(outcome, issued);
    }

    /// The wait `Condition::Frames(frames)`, with the method's timeout: it keeps frames coming
    /// and counts those presented after the request.
    fn serve(ctx: &mut ServeContext<'_, WaitOutcome>, params: FramesParams) -> Answer<WaitOutcome> {
        let mut wait = WaitParams::new(ctx.window, Condition::Frames(params.frames));
        wait.timeout_ms = params.timeout_ms;
        ctx.if_panics.set(AgentError::Malformed);
        ctx.runtime
            .park_agent_wait(ctx.state, wait, ctx.lease, ctx.park(), &ctx.if_panics);
        Answer::Later
    }
}

/// Serves a read of the element or render tree at the owner's turn.
fn inspect_now(
    ctx: &ServeContext<'_, InspectReading>,
    target: InspectTarget,
    params: &InspectParams,
) -> Answer<InspectReading> {
    // A render object's `kind` or an `inspect` override is app code.
    ctx.if_panics.set(AgentError::InspectPanicked);
    Answer::Now(super::agent_inspect::inspect(ctx.state, target, params))
}

impl Serve for method::InspectWidgetTree {
    type Hold = hold::Nothing;

    fn serve(
        ctx: &mut ServeContext<'_, InspectReading>,
        params: InspectParams,
    ) -> Answer<InspectReading> {
        inspect_now(ctx, InspectTarget::Widgets, &params)
    }
}

impl Serve for method::InspectRenderTree {
    type Hold = hold::Nothing;

    fn serve(
        ctx: &mut ServeContext<'_, InspectReading>,
        params: InspectParams,
    ) -> Answer<InspectReading> {
        inspect_now(ctx, InspectTarget::Render, &params)
    }
}

impl Serve for method::InspectLayerTree {
    type Hold = hold::Nothing;

    /// Parked for the next scene the window shows.
    fn serve(
        ctx: &mut ServeContext<'_, InspectReading>,
        params: InspectParams,
    ) -> Answer<InspectReading> {
        ctx.runtime
            .park_agent_layer_read(ctx.state, &params, ctx.lease, ctx.park());
        Answer::Later
    }
}

impl Serve for method::ClockSet {
    type Hold = hold::Clock;

    fn serve(
        ctx: &mut ServeContext<'_, ClockState, hold::Clock>,
        params: ClockParams,
    ) -> Answer<ClockState> {
        let result = ctx.held.apply(params.request).map(|(state, demand)| {
            if demand {
                // An accepted inspection sample outlives animation pause or run completion.
                ctx.state
                    .clock()
                    .mark_demand(flui_scheduler::DemandKind::Host);
                ctx.wake_frame_after();
            }
            state
        });
        Answer::Now(result)
    }
}

impl Serve for method::WindowAnnouncements {
    type Hold = hold::Nothing;

    fn serve(
        ctx: &mut ServeContext<'_, AnnouncementJournal>,
        params: AnnouncementsParams,
    ) -> Answer<AnnouncementJournal> {
        Answer::Now(Ok(ctx.state.pipeline().with(|pipeline| {
            pipeline
                .semantics_owner()
                .map_or_default(|owner| owner.announcement_journal(&params))
        })))
    }
}

impl Serve for method::InputJournal {
    type Hold = hold::Nothing;

    fn serve(ctx: &mut ServeContext<'_, Journal>, params: JournalParams) -> Answer<Journal> {
        Answer::Now(Ok(agent_journal::read(ctx.state, &params)))
    }
}

impl Serve for method::WindowLog {
    type Hold = hold::Nothing;

    fn serve(ctx: &mut ServeContext<'_, LogJournal>, params: LogParams) -> Answer<LogJournal> {
        Answer::Now(Ok(agent_log::read(ctx.state, &params)))
    }
}
