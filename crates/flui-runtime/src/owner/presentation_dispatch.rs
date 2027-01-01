use std::cell::Cell;
use std::rc::{Rc, Weak};

use crate::ui_runtime::UiRuntime;
use flui_foundation::{
    PresentationAddress,
    geometry::WindowMetrics,
    panic::{FirstPanic, catch},
};
use flui_interaction::ids::InputSurface;
use flui_platform::transfer::drag::OsDragRequest;
use flui_platform::{Brightness, PlatformInput, WindowDisplay, WindowExecutionState, WindowInsets};

use crate::HostInput;

/// The display a window is on, as the host derived it from the platform's
/// snapshot: a value to *set*, including "unknown". It is a type of its own
/// because a coalesced batch must let a newer "unknown" replace an older known
/// display; a bare `Option<WindowDisplay>` would be merged as "keep the older
/// when the newer has nothing".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayUpdate(Option<WindowDisplay>);

impl DisplayUpdate {
    /// An update that sets the window's display to `display`.
    #[must_use]
    pub const fn new(display: Option<WindowDisplay>) -> Self {
        Self(display)
    }

    /// The display this update sets.
    #[must_use]
    pub const fn get(self) -> Option<WindowDisplay> {
        self.0
    }
}

/// Normalized observations of one native window, without backend-specific types.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum WindowObservation {
    /// The drawable area and its device-pixel ratio changed together.
    Metrics(WindowMetrics),
    /// Keyboard focus changed.
    Focus(bool),
    /// Visibility or occlusion changed.
    Visibility(bool),
    /// Reversible native execution eligibility changed.
    Execution(WindowExecutionState),
    /// Atomic window state sampled after registering native callbacks.
    Snapshot {
        /// Native execution eligibility.
        execution: WindowExecutionState,
        /// Keyboard focus.
        focused: bool,
        /// Window visibility.
        visible: bool,
    },
    /// Pointer entered or left the window.
    Hover(bool),
    /// The window moved and may now be on another display. Gesture geometry
    /// is re-read for new contacts when its display changed (ADR-0212 §2), and
    /// the window is handed its input regions again (ADR-0217 §5).
    Moved,
    /// The window's insets changed: the safe area, the soft keyboard and its
    /// motion, or the system-gesture edges (ADR-0277).
    Insets(WindowInsets),
    /// Normalized system appearance changed.
    Brightness(Brightness),
    /// The display the window is on, or that display's refresh period, changed.
    Display(DisplayUpdate),
    /// The window's published state may have changed. Carries nothing: the
    /// owner reads the state when it delivers this.
    State,
}

impl WindowObservation {
    pub(super) fn apply(
        self,
        runtime: &UiRuntime,
        address: PresentationAddress,
        effects: &dyn OwnerEffects,
    ) {
        runtime.apply_window_observation(address, self, &|metrics| {
            effects.resize_surface(address, metrics);
        });
    }
}

/// A window observation applied on its own, in arrival order: every
/// [`WindowObservation`] that never merges into [`PendingWindowState`].
#[derive(Clone, Copy, Debug)]
pub(super) enum OrderedObservation {
    Focus(bool),
    Visibility(bool),
    Execution(WindowExecutionState),
    Snapshot {
        execution: WindowExecutionState,
        focused: bool,
        visible: bool,
    },
    Hover(bool),
    Moved,
    State,
}

impl From<OrderedObservation> for WindowObservation {
    fn from(observation: OrderedObservation) -> Self {
        match observation {
            OrderedObservation::Focus(focused) => Self::Focus(focused),
            OrderedObservation::Visibility(visible) => Self::Visibility(visible),
            OrderedObservation::Execution(execution) => Self::Execution(execution),
            OrderedObservation::Snapshot {
                execution,
                focused,
                visible,
            } => Self::Snapshot {
                execution,
                focused,
                visible,
            },
            OrderedObservation::Hover(inside) => Self::Hover(inside),
            OrderedObservation::Moved => Self::Moved,
            OrderedObservation::State => Self::State,
        }
    }
}

impl UiRuntime {
    /// Apply one observation of `address`'s window, as
    /// [`HostInput::Window`] does: `resize_surface` takes accepted surface
    /// metrics before the logical metrics change. While a tap records, the
    /// observation is recorded after it applied (ADR-0215 §1).
    pub fn apply_window_observation(
        &self,
        address: PresentationAddress,
        observation: WindowObservation,
        resize_surface: &dyn Fn(WindowMetrics),
    ) {
        match PendingWindowState::from_observation(observation) {
            Ok(pending) => pending.apply(self, address, resize_surface),
            Err(ordered) => self.apply_ordered_observation(address, ordered),
        }
    }

    /// Apply an observation that is never merged; while a tap records, it is
    /// recorded after it applied.
    pub(super) fn apply_ordered_observation(
        &self,
        address: PresentationAddress,
        observation: OrderedObservation,
    ) {
        let id = address.presentation_id;
        let recording = self.begin_recorded_input();
        // What the recording keeps of the observation. A state notification
        // carries nothing a replay could honour: the owner read this host's
        // live window. What it did to the presentation is recorded instead, as
        // the move it was when the content went somewhere else.
        let mut recorded = Some(WindowObservation::from(observation));
        let applied = catch(|| match observation {
            OrderedObservation::Focus(focused) => self.update_window_focus(id, focused),
            OrderedObservation::Visibility(visible) => self.update_window_visibility(id, visible),
            OrderedObservation::Execution(execution) => {
                self.update_window_execution(id, execution);
            }
            OrderedObservation::Snapshot {
                execution,
                focused,
                visible,
            } => {
                self.synchronize_window_snapshot(id, execution, focused, visible);
            }
            OrderedObservation::Hover(inside) => self.handle_window_hover_addressed(id, inside),
            OrderedObservation::Moved => self.window_moved(id),
            OrderedObservation::State => {
                recorded = None;
                self.publish_window_state(id, || recorded = Some(WindowObservation::Moved));
            }
        });
        if recording && let Some(recorded) = recorded {
            self.record_applied(id, HostInput::Window(recorded), InputOutcome::Handled);
        }
        if let Err(payload) = applied {
            payload.raise();
        }
    }
}

/// State whose intermediate values are unobservable until the next queued
/// operation. Never merged across another window or an ordered event.
#[derive(Default)]
pub(super) struct PendingWindowState {
    metrics: Option<WindowMetrics>,
    insets: Option<WindowInsets>,
    brightness: Option<Brightness>,
    /// The newest display update; an update to "unknown" is still an update.
    display: Option<DisplayUpdate>,
}

impl PendingWindowState {
    fn metrics(metrics: WindowMetrics) -> Self {
        Self {
            metrics: Some(metrics),
            ..Self::default()
        }
    }

    pub(super) fn from_observation(
        observation: WindowObservation,
    ) -> Result<Self, OrderedObservation> {
        match observation {
            WindowObservation::Focus(focused) => Err(OrderedObservation::Focus(focused)),
            WindowObservation::Visibility(visible) => Err(OrderedObservation::Visibility(visible)),
            WindowObservation::Execution(execution) => {
                Err(OrderedObservation::Execution(execution))
            }
            WindowObservation::Snapshot {
                execution,
                focused,
                visible,
            } => Err(OrderedObservation::Snapshot {
                execution,
                focused,
                visible,
            }),
            WindowObservation::Hover(inside) => Err(OrderedObservation::Hover(inside)),
            WindowObservation::Moved => Err(OrderedObservation::Moved),
            WindowObservation::State => Err(OrderedObservation::State),
            WindowObservation::Metrics(metrics) => Ok(Self::metrics(metrics)),
            WindowObservation::Insets(insets) => Ok(Self {
                insets: Some(insets),
                ..Self::default()
            }),
            WindowObservation::Brightness(brightness) => Ok(Self {
                brightness: Some(brightness),
                ..Self::default()
            }),
            WindowObservation::Display(update) => Ok(Self {
                display: Some(update),
                ..Self::default()
            }),
        }
    }

    pub(super) fn merge(&mut self, newer: &Self) {
        self.metrics = newer.metrics.or(self.metrics);
        self.insets = newer.insets.or(self.insets);
        self.brightness = newer.brightness.or(self.brightness);
        self.display = newer.display.or(self.display);
    }

    /// Apply the pending values together; while a tap records, each applied
    /// value is recorded as its own observation (ADR-0215 §1).
    pub(super) fn apply(
        mut self,
        runtime: &UiRuntime,
        address: PresentationAddress,
        resize_surface: &dyn Fn(WindowMetrics),
    ) {
        let recording = runtime.begin_recorded_input();
        let id = address.presentation_id;
        let mut first = FirstPanic::new();
        // A display update asks for its own redraw, and only when it changes the
        // display the presentation holds (see `UiRuntime::apply_window_display`).
        let redraw = self.metrics.is_some() || self.insets.is_some() || self.brightness.is_some();
        // Each step below runs contained so the first failure is kept.
        if let Some(metrics) = self.metrics {
            first.contain(|| {
                resize_surface(metrics);
                runtime.set_presentation_device_pixel_ratio(id, metrics.scale());
            });
            if first.is_held() {
                // A merged batch still owns independent appearance/safe-area
                // observations. A failed surface update must not discard them
                // or publish geometry the native adapter did not accept.
                self.metrics = None;
            }
        }
        if self.metrics.is_some() {
            first.contain(|| runtime.refresh_gesture_context_for(id));
        }
        // The keyboard is held before the media query's update wakes anything:
        // a wake that panics must not leave the next frame sampling a motion
        // this observation replaced.
        if let Some(insets) = self.insets {
            runtime.hold_keyboard_inset_for(id, insets.keyboard());
        }
        first.contain(|| {
            let shown_brightness = (self.brightness)
                .and_then(|brightness| runtime.observe_brightness_for(id, brightness));
            if let Some(source) = runtime.media_query_for(id) {
                // A floating keyboard's frame is where it comes to rest,
                // published at once and beside the media data (ADR-0373).
                // Both are committed before the one wake of the root.
                let floated = self.insets.and_then(|insets| {
                    source.commit_floating_keyboard(insets.keyboard().floating_frame())
                });
                let changed = source.commit(|data| {
                    if let Some(metrics) = self.metrics {
                        data.size = metrics.logical();
                        data.device_pixel_ratio = metrics.scale().get();
                    }
                    if let Some(insets) = self.insets {
                        data.view_padding = insets.safe_area();
                        data.system_gesture_insets = insets.system_gestures();
                        // A moving keyboard's inset is sampled by each frame at
                        // its vsync (ADR-0277 §3); one at rest is its target.
                        let keyboard = insets.keyboard();
                        if keyboard.motion().is_none() {
                            data.view_insets = keyboard.target();
                        }
                    }
                    if let Some(brightness) = shown_brightness {
                        data.platform_brightness = brightness;
                    }
                });
                if let Some(root) = changed.or(floated) {
                    root.schedule(flui_view::RebuildReason::StateChange);
                }
            }
        });
        if let Some(update) = self.display {
            first.contain(|| {
                runtime.apply_window_display(id, update.get());
            });
        }
        if redraw {
            first.contain(|| runtime.request_redraw_of(id));
        }
        if recording {
            let applied = [
                self.metrics.map(WindowObservation::Metrics),
                self.insets.map(WindowObservation::Insets),
                self.brightness.map(WindowObservation::Brightness),
                // A display update is not recorded: its `DisplayId` names a
                // display of this host's platform instance (ADR-0236 §3),
                // which a replaying host cannot be handed.
            ];
            for observation in applied.into_iter().flatten() {
                runtime.record_applied(id, HostInput::Window(observation), InputOutcome::Handled);
            }
        }
        first.resume();
    }
}

use super::{Delivery, DispatchError, OwnerCore, OwnerEffects, OwnerHost, RuntimeWork};

/// Input disposition. Only `Unhandled` permits native default handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "only `Unhandled` permits native default handling, so a host decides on each outcome"
)]
pub enum InputOutcome {
    /// The framework handled the input.
    Handled,
    /// Keyboard input ran synchronously and no framework handler consumed it,
    /// or an assistive request reached no handler.
    Unhandled,
    /// Input was accepted for later delivery; suppress native default handling.
    Queued,
}

/// Weak authority for one exact presentation incarnation.
#[derive(Clone)]
pub struct PresentationDispatcher {
    owner: Weak<OwnerCore>,
    address: PresentationAddress,
}

impl std::fmt::Debug for PresentationDispatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresentationDispatcher")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl PresentationDispatcher {
    /// Install the native producer's read policy for this exact presentation.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn install_captured_text_sizing(
        &self,
        source: flui_painting::TextSizingSource,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(
            RuntimeWork::TextSizingInstall(self.address, source),
            effects,
        )
    }

    /// Offer retained requests after an actual native readiness opportunity.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn service_text_sizing_source(
        &self,
        source: &flui_painting::TextSizingSource,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(
            RuntimeWork::TextSizingService(self.address, source.clone()),
            effects,
        )
    }

    /// Withdraw only this producer's numeric source and pending work.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn withdraw_captured_text_sizing(
        &self,
        source: &flui_painting::TextSizingSource,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(
            RuntimeWork::TextSizingWithdraw(self.address, source.clone()),
            effects,
        )
    }

    /// Inject a fault or reentrant operation through the real delivery machinery.
    /// Available only to test consumers; production work uses closed operations.
    ///
    /// # Errors
    /// Refuses an expired host or presentation, or an active publication.
    #[cfg(feature = "testing")]
    #[doc(hidden)]
    pub fn test_callback(
        &self,
        run: Box<dyn FnOnce(&UiRuntime)>,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::TestCallback(self.address, run), effects)
    }

    /// Open `url`, a URL the platform opened for the application, in this
    /// presentation (`UiRuntime::open_url`), in order with the input and
    /// frames already accepted: one admitted before the presentation's first
    /// frame opens its first `Router` on it. A refusal is logged, by its kind
    /// and not its text, and leaves the stack unchanged.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn open_url(
        &self,
        url: String,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::OpenUrl(self.address, url), effects)
    }

    /// Deliver a system Back action (`UiRuntime::handle_system_back`) to this
    /// presentation in order with already accepted input and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn system_back(&self, effects: &dyn OwnerEffects) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::SystemBack(self.address), effects)
    }

    /// Deliver a platform-initiated location traversal
    /// (`UiRuntime::handle_system_location`, ADR-0546) to this presentation in
    /// order with already accepted input and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn system_location(
        &self,
        location: String,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::SystemLocation(self.address, location), effects)
    }

    /// Deliver a live predictive-back gesture update
    /// (`UiRuntime::handle_back_gesture`, ADR-0547) to this presentation in
    /// order with already accepted input and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn back_gesture(
        &self,
        event: flui_platform::BackGestureEvent,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::BackGesture(self.address, event), effects)
    }

    /// Deliver what the window system made of popup `id` of this presentation's
    /// window (`UiRuntime::handle_popup`), in order with already accepted input
    /// and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn popup(
        &self,
        id: flui_foundation::PopupId,
        event: flui_platform::popup::PopupEvent,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::Popup(self.address, id, event), effects)
    }

    /// Deliver what became of native view `id` of this presentation's window
    /// (`UiRuntime::handle_native_view`), in order with already accepted input and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn native_view(
        &self,
        id: flui_foundation::NativeViewId,
        event: flui_platform::native_view::NativeViewEvent,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::NativeView(self.address, id, event), effects)
    }

    /// Deliver what the user did in the system's menu bar with the menus of
    /// this presentation's window (`UiRuntime::handle_menu_bar`), in order with
    /// already accepted input and frames.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn menu_bar(
        &self,
        event: flui_platform::menu::MenuBarEvent,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::MenuBar(self.address, event), effects)
    }

    /// Whether entry `id` of the menus this presentation's window has in the
    /// system's bar can be chosen now (`UiRuntime::is_menu_entry_enabled`). A
    /// question that has to wait behind work already running is answered no
    /// and forgotten.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn is_menu_entry_enabled(
        &self,
        id: flui_platform::menu::MenuEntryId,
        effects: &dyn OwnerEffects,
    ) -> Result<bool, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        let answer = Rc::new(Cell::new(false));
        let asked = RuntimeWork::MenuEntry(self.address, id, Rc::downgrade(&answer));
        core.deliver(asked, effects)?;
        Ok(answer.get())
    }

    /// The request of the drag that leaves this presentation's window with `press`,
    /// which the platform lifts (`UiRuntime::lift`). A question that has to wait
    /// behind work already running is answered `None` and forgotten, with the press
    /// as it was.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host or active publication.
    pub fn lift(
        &self,
        press: flui_foundation::PressId,
        effects: &dyn OwnerEffects,
    ) -> Result<Option<OsDragRequest>, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        let answer = Rc::new(Cell::new(None));
        let asked = RuntimeWork::Lift(self.address, press, Rc::downgrade(&answer));
        core.deliver(asked, effects)?;
        Ok(answer.take())
    }

    /// Fence new presentation work immediately and close after already accepted work.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host, or active publication.
    pub fn close(&self, effects: &dyn OwnerEffects) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::Close(self.address), effects)
    }

    /// Admit one unit of host input to the owner FIFO — the runtime's only
    /// input path (ADR-0207 §1) — and deliver within the remaining budget.
    ///
    /// Older accepted work always precedes it, including across native
    /// callbacks; a native event that arrives while a callback runs joins the
    /// queue behind it, never dropped. The runtime unwraps the value: platform
    /// input goes to the presentation's gesture, focus and text-input owners,
    /// a window observation updates its metrics and lifecycle, a frame paces
    /// its gesture sampling at the vsync and then renders.
    ///
    /// An AT request takes the path the window's accessibility bridge sends
    /// it on (ADR-0207, amendment): it is queued in the runtime's command
    /// inbox and reaches its semantics owner at the next owner turn's Idle
    /// drain, before that turn's frame begins, and the answer is
    /// [`InputOutcome::Queued`].
    ///
    /// Adjacent pending metrics, safe-area and brightness observations for
    /// this exact window keep their latest values together; any other input
    /// ends that segment, and observations already executing are never
    /// replaced.
    ///
    /// Only a keyboard event that ran synchronously and found no handler is
    /// [`InputOutcome::Unhandled`], which permits the native default. Queued
    /// input suppresses it because the framework cannot answer synchronously.
    ///
    /// An OS drag that dropped on a window or left it is taken while the
    /// runtime is there, a closing or closed window included: nobody takes a
    /// drop there, and the source of the drag hears so.
    ///
    /// # Errors
    /// Refuses an expired target or host, or an active publication;
    /// [`DispatchError::InboxFull`] for an AT request the runtime's inbox
    /// has no room for.
    pub fn dispatch(
        &self,
        input: HostInput,
        effects: &dyn OwnerEffects,
    ) -> Result<InputOutcome, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        let delivered = match input {
            HostInput::Platform(input) => {
                return self.platform_input(&core, InputSurface::Window, input, effects);
            }
            HostInput::Window(observation) => {
                let work = match PendingWindowState::from_observation(observation) {
                    Ok(state) => RuntimeWork::WindowState(self.address, Box::new(state)),
                    Err(event) => RuntimeWork::Observation(self.address, event),
                };
                core.deliver(work, effects)?
            }
            HostInput::Frame {
                vsync,
                target_present,
                interval,
                presented,
            } => {
                let mut request = flui_platform::FrameRequest::new(vsync);
                if let Some(shown) = target_present {
                    request = request.target_present(shown);
                }
                if let Some(interval) = interval {
                    request = request.interval(interval);
                }
                if let Some(presented) = presented {
                    request = request.presented(presented.of_presentation(self.address));
                }
                core.deliver(
                    RuntimeWork::Frame(self.address, super::text_sizing::FrameRun::first(request)),
                    effects,
                )?
            }
            HostInput::Accessibility(request) => {
                return self.queue_command(&core, |sender| sender.send_accessibility(request));
            }
            HostInput::AssistiveFocus(node) => {
                return self.queue_command(&core, |sender| sender.send_assistive_focus(node));
            }
        };
        Ok(match delivered {
            Delivery::Driven => InputOutcome::Handled,
            Delivery::Queued => InputOutcome::Queued,
        })
    }

    /// [`dispatch`](Self::dispatch) platform input a surface of this
    /// presentation's window reported: the window itself, a popup of it, or a surface
    /// embedded in it that its gesture binding minted, whose contacts, hover
    /// and latches stay its own (ADR-0207 §5). The same owner FIFO admits it.
    ///
    /// # Errors
    /// Refuses an expired target or host, or an active publication.
    pub fn dispatch_on(
        &self,
        surface: InputSurface,
        input: PlatformInput,
        effects: &dyn OwnerEffects,
    ) -> Result<InputOutcome, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        self.platform_input(&core, surface, input, effects)
    }

    /// Queue an AT request or cursor move in the addressed runtime's command
    /// inbox, stamped for this presentation, as its accessibility bridge does.
    fn queue_command(
        &self,
        core: &OwnerCore,
        send: impl FnOnce(
            &crate::ui_runtime::UiCommandSender,
        ) -> Result<(), crate::ui_runtime::CommandSendError>,
    ) -> Result<InputOutcome, DispatchError> {
        let sender = {
            let state = core.state.try_borrow().map_err(|_| DispatchError::Busy)?;
            let index = state.authorizer(self.address)?;
            state.runtimes[index]
                .factory
                .command_sender_for(self.address.presentation_id)
        };
        // No owner borrow is held: the send wakes the host.
        match send(&sender) {
            Ok(()) => Ok(InputOutcome::Queued),
            Err(crate::ui_runtime::CommandSendError::ChannelFull { .. }) => {
                Err(DispatchError::InboxFull)
            }
            Err(crate::ui_runtime::CommandSendError::OwnerGone { .. }) => {
                Err(DispatchError::UnknownRuntime)
            }
        }
    }

    fn platform_input(
        &self,
        core: &Rc<OwnerCore>,
        surface: InputSurface,
        input: PlatformInput,
        effects: &dyn OwnerEffects,
    ) -> Result<InputOutcome, DispatchError> {
        if matches!(input, PlatformInput::Keyboard(_)) {
            let reply = Rc::new(Cell::new(None));
            core.deliver(
                RuntimeWork::Input {
                    address: self.address,
                    surface,
                    input,
                    reply: Some(Rc::clone(&reply)),
                },
                effects,
            )?;
            match reply.get() {
                Some(false) => Ok(InputOutcome::Unhandled),
                Some(true) => Ok(InputOutcome::Handled),
                None => Ok(InputOutcome::Queued),
            }
        } else {
            let delivery = core.deliver(
                RuntimeWork::Input {
                    address: self.address,
                    surface,
                    input,
                    reply: None,
                },
                effects,
            )?;
            match delivery {
                Delivery::Driven => Ok(InputOutcome::Handled),
                Delivery::Queued => Ok(InputOutcome::Queued),
            }
        }
    }
}

impl OwnerHost {
    /// Acquire input authority for an exact presentation.
    ///
    /// # Errors
    /// Refuses an expired target, a closed host, or an active publication.
    pub fn presentation_dispatcher(
        &self,
        address: PresentationAddress,
    ) -> Result<PresentationDispatcher, DispatchError> {
        self.core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?
            .authorizer(address)?;
        Ok(PresentationDispatcher {
            owner: Rc::downgrade(&self.core),
            address,
        })
    }

    /// Deliver platform input for `address` on `surface`.
    ///
    /// Unlike `presentation_dispatcher(address)?.dispatch_on(...)`, an ended OS
    /// drag (`DragDropEvent::Dropped | Exited`) still reaches a closing or
    /// closed presentation while its runtime lives so the drag source receives
    /// a refusal instead of hanging (matching `RuntimeWork::validate_admission`).
    ///
    /// # Errors
    /// Refuses an expired target, a closed host, or an active publication.
    pub fn dispatch_input_on(
        &self,
        address: PresentationAddress,
        surface: InputSurface,
        input: PlatformInput,
        effects: &dyn OwnerEffects,
    ) -> Result<InputOutcome, DispatchError> {
        let ended_os_drag = matches!(
            input,
            PlatformInput::DragDrop(
                flui_platform::DragDropEvent::Dropped { .. }
                    | flui_platform::DragDropEvent::Exited { .. }
            )
        );
        {
            let state = self
                .core
                .state
                .try_borrow()
                .map_err(|_| DispatchError::Busy)?;
            if ended_os_drag {
                let _ = state.runtime_index(address.ui_runtime_id)?;
            } else {
                let _ = state.authorizer(address)?;
            }
        }
        let target = PresentationDispatcher {
            owner: Rc::downgrade(&self.core),
            address,
        };
        target.dispatch_on(surface, input, effects)
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::PresentationAddress;
    use flui_platform::Brightness;

    use super::{PendingWindowState, WindowObservation};
    use crate::ui_runtime::UiRuntime;

    /// A secondary window's appearance batch reschedules that window, not the
    /// primary.
    fn a_window_state_batch_redraws_the_window_it_came_from() {
        let mut runtime = UiRuntime::for_test();
        let primary = runtime.presentation_id();
        let secondary = runtime.install_second_presentation_for_test();
        for id in [primary, secondary] {
            let _ = runtime.take_redraw_pending_for_test(id);
        }

        PendingWindowState::from_observation(WindowObservation::Brightness(Brightness::Dark))
            .expect("appearance is a pending window state")
            .apply(
                &runtime,
                PresentationAddress {
                    ui_runtime_id: runtime.id(),
                    presentation_id: secondary,
                },
                &|_| {},
            );

        assert_eq!(runtime.take_redraw_pending_for_test(secondary), Some(true));
        assert_eq!(runtime.take_redraw_pending_for_test(primary), Some(false));
    }

    #[test]
    fn dispatch_input_on_admits_ended_os_drag_for_closing_presentation() {
        use flui_foundation::generation::Generation;
        use flui_foundation::geometry::{Point, WindowMetrics};
        use flui_foundation::{DataTransferId, UiRuntimeId};
        use flui_platform::transfer::data::TransferActions;
        use flui_platform::{DragDropEvent, ImeEvent, PlatformInput};

        use super::super::{
            DispatchError, InitializationOutcome, InstallInitialization, InstallToken,
            OwnerEffects, OwnerHost, RecoveryState,
        };
        use super::InputSurface;

        struct Effects;
        impl OwnerEffects for Effects {
            fn runtime_lifecycle(&self, _: UiRuntimeId, _: flui_scheduler::AppLifecycleState) {}
            fn runtimes_stopped(&self, _: RecoveryState) {}
            fn retire_host(&self, _: &[PresentationAddress], _: RecoveryState) {}
            fn commit_install(
                &self,
                _: InstallToken,
                _: RecoveryState,
            ) -> Option<InstallInitialization> {
                unreachable!("no install is pending")
            }
            fn finish_install(
                &self,
                _: PresentationAddress,
                _: InitializationOutcome,
                _: RecoveryState,
            ) {
            }
            fn cancel_install(&self, _: InstallToken, _: RecoveryState) {
                unreachable!("no install is pending")
            }
            fn resize_surface(&self, _: PresentationAddress, _: WindowMetrics) {}
            fn frame(&self, _: PresentationAddress, _: &mut UiRuntime) {}
            fn retire_presentation(&self, _: PresentationAddress, _: Option<PresentationAddress>) {}
            fn after_turn(&self, _: RecoveryState) {}
            fn request_continuation(&self) -> bool {
                true
            }
        }

        let owner = OwnerHost::new();
        let mut runtime = UiRuntime::for_test();
        let secondary = runtime.install_second_presentation_for_test();
        let secondary_addr = PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: secondary,
        };
        let _ = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish runtime")
            .commit();

        let effects = Effects;
        // Close secondary while inside a callback so its Close work is queued
        // (presentation is in Closing state while the runtime remains live).
        let _callback = owner.begin_callback(&effects).expect("callback begins");
        let dispatcher = owner
            .presentation_dispatcher(secondary_addr)
            .expect("secondary dispatcher");
        dispatcher.close(&effects).expect("close queued");

        assert!(
            matches!(
                owner.dispatch_input_on(
                    secondary_addr,
                    InputSurface::Window,
                    PlatformInput::Ime(ImeEvent::Enabled),
                    &effects,
                ),
                Err(DispatchError::PresentationClosing | DispatchError::UnknownPresentation)
            ),
            "non-drag-end input must still be refused on a closing or closed presentation"
        );

        let transfer_id = DataTransferId::new_gen(0, Generation::FIRST);
        assert!(
            owner
                .dispatch_input_on(
                    secondary_addr,
                    InputSurface::Window,
                    PlatformInput::DragDrop(DragDropEvent::Exited { id: transfer_id }),
                    &effects,
                )
                .is_ok(),
            "DragDropEvent::Exited must still reach a closing presentation's runtime"
        );
        assert!(
            owner
                .dispatch_input_on(
                    secondary_addr,
                    InputSurface::Window,
                    PlatformInput::DragDrop(DragDropEvent::Dropped {
                        id: transfer_id,
                        action: TransferActions::COPY,
                        position: Some(Point::new(0.0, 0.0)),
                    }),
                    &effects,
                )
                .is_ok(),
            "DragDropEvent::Dropped must still reach a closing presentation's runtime"
        );
    }

    #[test]
    fn window_state_batches() {
        crate::table_test::run_table(
            "window_state_batches",
            &[(
                "a_window_state_batch_redraws_the_window_it_came_from",
                a_window_state_batch_redraws_the_window_it_came_from as fn(),
            )],
        );
    }
}
