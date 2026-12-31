use std::cell::Cell;
use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{PresentationAddress, UiRuntimeId};
use flui_platform::{DragDropEvent, PlatformInput};
use flui_scheduler::AppLifecycleState;

use super::{Delivery, DispatchError, OwnerCore, OwnerEffects, OwnerHost, OwnerState, OwnerWork};
use crate::ui_runtime::UiRuntime;

/// Work belonging to the runtime independently of any presentation's lifetime.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum RuntimeOperation {
    /// Invalidate text and layout after the host font collection changes.
    FontsChanged,
    /// Drain accepted commands and poll ready async work without producing a frame.
    Background,
    /// Destroy a portion of what left the trees, and nothing else
    /// ([`UiRuntime::free_retired`], ADR-0541 §3).
    FreeRetired,
    /// Apply the host lifecycle to all presentations in this runtime.
    Lifecycle(AppLifecycleState),
    /// Deliver a system notice to every presentation in this runtime.
    HostNotice(flui_platform::HostNotice),
    /// Irreversibly stop every presentation in this runtime without removing it.
    Stop,
    /// Reassemble the runtime's mounted presentations with the code now loaded.
    #[cfg(feature = "hot-reload")]
    Reassemble,
}

/// Weak runtime authority, independent of the window that originally hosted it.
#[derive(Clone)]
pub struct RuntimeDispatcher {
    owner: Weak<OwnerCore>,
    id: UiRuntimeId,
}

impl std::fmt::Debug for RuntimeDispatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeDispatcher")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl RuntimeDispatcher {
    /// Admit a runtime operation to the same FIFO as frame deliveries.
    ///
    /// # Errors
    /// Refuses an expired runtime or host, or an active publication.
    pub fn deliver(
        &self,
        operation: RuntimeOperation,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::Runtime(self.id, operation), effects)
    }
}

impl OwnerHost {
    /// Acquire authority for runtime-wide work without choosing a representative window.
    ///
    /// # Errors
    /// Refuses an absent runtime, a closed host, or an active publication.
    pub fn runtime_dispatcher(&self, id: UiRuntimeId) -> Result<RuntimeDispatcher, DispatchError> {
        self.core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?
            .runtime_index(id)?;
        Ok(RuntimeDispatcher {
            owner: Rc::downgrade(&self.core),
            id,
        })
    }
}

pub(super) enum RuntimeWork {
    Initialize(super::InstallInitialization),
    SurfaceRestored(PresentationAddress),
    Close(PresentationAddress),
    Observation(
        PresentationAddress,
        super::presentation_dispatch::OrderedObservation,
    ),
    WindowState(
        PresentationAddress,
        // Boxed: the window-state coalescer carries a whole `WindowInsets`,
        // several times any other work item.
        Box<super::presentation_dispatch::PendingWindowState>,
    ),
    /// A frame and its vsync on the event timeline.
    Frame(PresentationAddress, super::text_sizing::FrameRun),
    TextSizingInstall(PresentationAddress, flui_painting::TextSizingSource),
    TextSizingService(PresentationAddress, flui_painting::TextSizingSource),
    TextSizingWithdraw(PresentationAddress, flui_painting::TextSizingSource),
    /// A URL the platform opened, for the presentation's URL owner
    /// (`UiRuntime::open_url`).
    OpenUrl(PresentationAddress, String),
    /// A system Back action from the platform shell (`UiRuntime::handle_system_back`).
    SystemBack(PresentationAddress),
    /// A browser history traversal to `location` (`UiRuntime::handle_system_location`, ADR-0546).
    SystemLocation(PresentationAddress, String),
    /// A live predictive-back gesture update (`UiRuntime::handle_back_gesture`, ADR-0547).
    BackGesture(PresentationAddress, flui_platform::BackGestureEvent),
    /// What the window system made of a popup of the presentation's window
    /// (`UiRuntime::handle_popup`).
    Popup(
        PresentationAddress,
        flui_foundation::PopupId,
        flui_platform::popup::PopupEvent,
    ),
    /// What became of a native view of the presentation's window
    /// (`UiRuntime::handle_native_view`).
    NativeView(
        PresentationAddress,
        flui_foundation::NativeViewId,
        flui_platform::native_view::NativeViewEvent,
    ),
    /// What the user did in the system's menu bar (`UiRuntime::handle_menu_bar`).
    MenuBar(PresentationAddress, flui_platform::menu::MenuBarEvent),
    /// Whether an entry of the window's menus in that bar can be chosen, for as
    /// long as somebody waits for the answer (`UiRuntime::is_menu_entry_enabled`).
    MenuEntry(
        PresentationAddress,
        flui_platform::menu::MenuEntryId,
        Weak<Cell<bool>>,
    ),
    /// The drag of a press the platform lifts, for as long as somebody waits for
    /// the answer (`UiRuntime::lift`).
    Lift(
        PresentationAddress,
        flui_foundation::PressId,
        Weak<Cell<Option<flui_platform::transfer::drag::OsDragRequest>>>,
    ),
    TextSizingSettled(
        PresentationAddress,
        crate::ui_runtime::TextSizingWork,
        crate::ui_runtime::TextSizingSettlement,
        // The frame a ready answer runs again now, while the delivery that asked for it lasts.
        Option<super::text_sizing::FrameRun>,
    ),
    Runtime(UiRuntimeId, RuntimeOperation),
    Preferences(UiRuntimeId, super::SystemPreferencesSnapshot),
    /// The user pressed in a window of another UI runtime, with these popups open
    /// (`UiRuntime::dismiss_popups_for_a_press`).
    PressedElsewhere(UiRuntimeId, crate::ui_runtime::popups::OpenPopups),
    #[cfg(feature = "testing")]
    TestCallback(PresentationAddress, Box<dyn FnOnce(&UiRuntime)>),
    Input {
        address: PresentationAddress,
        surface: flui_interaction::ids::InputSurface,
        input: PlatformInput,
        reply: Option<Rc<Cell<Option<bool>>>>,
    },
}

impl RuntimeWork {
    pub(super) fn report_address(&self, runtime: &UiRuntime) -> PresentationAddress {
        match self {
            Self::Initialize(initial) => initial.address,
            Self::SurfaceRestored(address)
            | Self::Close(address)
            | Self::Observation(address, _)
            | Self::WindowState(address, _)
            | Self::Frame(address, _)
            | Self::TextSizingInstall(address, _)
            | Self::TextSizingService(address, _)
            | Self::TextSizingWithdraw(address, _)
            | Self::OpenUrl(address, _)
            | Self::SystemBack(address)
            | Self::SystemLocation(address, _)
            | Self::BackGesture(address, _)
            | Self::Popup(address, ..)
            | Self::NativeView(address, ..)
            | Self::MenuBar(address, _)
            | Self::MenuEntry(address, ..)
            | Self::Lift(address, ..)
            | Self::TextSizingSettled(address, ..)
            | Self::Input { address, .. } => *address,
            Self::Runtime(_, _) | Self::Preferences(_, _) | Self::PressedElsewhere(..) => {
                PresentationAddress {
                    ui_runtime_id: runtime.id(),
                    presentation_id: runtime.presentation_id(),
                }
            }
            #[cfg(feature = "testing")]
            Self::TestCallback(address, _) => *address,
        }
    }
    /// Fold `newer` into `self` when it only repeats what is already queued
    /// directly in front of it: window-state samples of one presentation merge,
    /// and a memory-pressure notice at a level the runtime is already queued to
    /// hear collapses into it. Trimming twice for one level frees nothing the
    /// first did not, and subscribers learn nothing from the repeat.
    pub(super) fn merge_pending_state(&mut self, newer: &Self) -> bool {
        match (self, newer) {
            (Self::WindowState(address, state), Self::WindowState(next_address, next))
                if address == next_address =>
            {
                state.merge(next);
                true
            }
            (
                Self::Runtime(id, RuntimeOperation::HostNotice(queued)),
                Self::Runtime(next_id, RuntimeOperation::HostNotice(next)),
            ) => {
                id == next_id
                    && matches!(
                        (queued, next),
                        (
                            flui_platform::HostNotice::MemoryPressure(queued),
                            flui_platform::HostNotice::MemoryPressure(next),
                        ) if queued == next
                    )
            }
            _ => false,
        }
    }
    /// The runtime of an OS drag that ended over a window: it dropped there or left. The window
    /// may be closing or closed by then, and the source of the drag still waits to hear how a drop
    /// ended, so the event reaches the runtime, which refuses it on the window's behalf.
    fn ended_os_drag(&self) -> Option<UiRuntimeId> {
        match self {
            Self::Input {
                address,
                input:
                    PlatformInput::DragDrop(
                        DragDropEvent::Dropped { .. } | DragDropEvent::Exited { .. },
                    ),
                ..
            } => Some(address.ui_runtime_id),
            _ => None,
        }
    }

    pub(super) fn validate_admission(&self, state: &OwnerState) -> Result<usize, DispatchError> {
        if let Some(runtime) = self.ended_os_drag() {
            return state.runtime_index(runtime).map_err(DispatchError::from);
        }
        match self {
            Self::Initialize(initial) => state.authorizer(initial.address),
            Self::Frame(address, _)
            | Self::SurfaceRestored(address)
            | Self::Close(address)
            | Self::Observation(address, _)
            | Self::WindowState(address, _)
            | Self::TextSizingInstall(address, _)
            | Self::TextSizingService(address, _)
            | Self::TextSizingWithdraw(address, _)
            | Self::OpenUrl(address, _)
            | Self::SystemBack(address)
            | Self::SystemLocation(address, _)
            | Self::BackGesture(address, _)
            | Self::Popup(address, ..)
            | Self::NativeView(address, ..)
            | Self::MenuBar(address, _)
            | Self::MenuEntry(address, ..)
            | Self::Lift(address, ..)
            | Self::TextSizingSettled(address, ..)
            | Self::Input { address, .. } => state.authorizer(*address),
            Self::Runtime(id, _) | Self::Preferences(id, _) | Self::PressedElsewhere(id, _) => {
                state.runtime_index(*id)
            }
            #[cfg(feature = "testing")]
            Self::TestCallback(address, _) => state.authorizer(*address),
        }
        .map_err(DispatchError::from)
    }

    pub(super) fn validate(&self, state: &OwnerState) -> Result<usize, DispatchError> {
        if let Some(runtime) = self.ended_os_drag() {
            return state.runtime_index(runtime).map_err(DispatchError::from);
        }
        match self {
            Self::Initialize(initial) => state.presentation_index(initial.address),
            Self::Frame(address, _)
            | Self::SurfaceRestored(address)
            | Self::Close(address)
            | Self::Observation(address, _)
            | Self::WindowState(address, _)
            | Self::TextSizingInstall(address, _)
            | Self::TextSizingService(address, _)
            | Self::TextSizingWithdraw(address, _)
            | Self::OpenUrl(address, _)
            | Self::SystemBack(address)
            | Self::SystemLocation(address, _)
            | Self::BackGesture(address, _)
            | Self::Popup(address, ..)
            | Self::NativeView(address, ..)
            | Self::MenuBar(address, _)
            | Self::MenuEntry(address, ..)
            | Self::Lift(address, ..)
            | Self::TextSizingSettled(address, ..)
            | Self::Input { address, .. } => state.presentation_index(*address),
            Self::Runtime(id, _) | Self::Preferences(id, _) | Self::PressedElsewhere(id, _) => {
                state.runtime_index(*id)
            }
            #[cfg(feature = "testing")]
            Self::TestCallback(address, _) => state.presentation_index(*address),
        }
        .map_err(DispatchError::from)
    }

    /// Whether the work can bring a press to a window of `runtime`: input that is one, or, while a
    /// development agent is attached, whatever may run what the agent injects.
    fn may_press(&self, runtime: &UiRuntime) -> bool {
        match self {
            Self::Input { input, .. } => crate::ui_runtime::begins_contact(input),
            _ => runtime.may_inject_input(),
        }
    }

    pub(super) fn run(self, core: &OwnerCore, runtime: &mut UiRuntime, effects: &dyn OwnerEffects) {
        let mut first = FirstPanic::new();
        // Read before the press reaches the application, whose handler may open a popup in another
        // window.
        let popups = if self.may_press(runtime) {
            core.popups_elsewhere(runtime.id())
        } else {
            Vec::new()
        };
        first.contain(|| self.run_in_turn(core, runtime, effects));
        // The dispatch's turn has closed. Every entry of a host's loop comes through here, and a
        // turn the runtime ran inside it was not the outermost: a host that composes no half of
        // its own has the waits that read settledness answered now, from the runtime's
        // (ADR-0400 §3), behind the work's own failure.
        first.contain(|| runtime.answer_settled_from_own_half());
        if runtime.take_press() {
            core.dismiss_next(popups);
        }
        first.resume();
    }

    /// The work itself, inside one geometry turn.
    fn run_in_turn(self, core: &OwnerCore, runtime: &mut UiRuntime, effects: &dyn OwnerEffects) {
        let _geometry_turn = runtime.begin_geometry_turn();
        match self {
            Self::Initialize(initial) => runtime.enter(|runtime| {
                let preferences = core.state.borrow().preferences.current.clone();
                if let Some(snapshot) = preferences {
                    runtime.apply_preferences(snapshot);
                }
                for observation in initial.observations {
                    observation.apply(runtime, initial.address, effects);
                }
                if let Some(lifecycle) = initial.lifecycle {
                    effects.runtime_lifecycle(initial.address.ui_runtime_id, lifecycle);
                    runtime.update_host_lifecycle(lifecycle);
                } else {
                    runtime.synchronize_window_lifecycle();
                }
            }),
            Self::Preferences(_, snapshot) => {
                runtime.enter(|runtime| runtime.apply_preferences(snapshot));
            }
            Self::PressedElsewhere(_, popups) => {
                runtime.dismiss_popups_for_a_press(popups).resume();
            }
            #[cfg(feature = "testing")]
            Self::TestCallback(_, run) => runtime.enter(run),
            Self::SurfaceRestored(address) => {
                runtime.enter(|runtime| runtime.surface_restored(address.presentation_id));
            }
            Self::Close(address) => core.close_presentation(runtime, address, effects),
            Self::Observation(address, observation) => {
                runtime.enter(|runtime| runtime.apply_ordered_observation(address, observation));
            }
            Self::WindowState(address, state) => {
                runtime.enter(|runtime| {
                    state.apply(runtime, address, &|metrics| {
                        effects.resize_surface(address, metrics);
                    });
                });
            }
            Self::Frame(address, frame) => {
                // Another frame may have drawn it since its sizes were answered.
                if frame.is_resumed() && !runtime.presentation_owes_frame(address.presentation_id) {
                    return;
                }
                // The interaction layer samples this frame at its vsync, on
                // the timeline input arrives on (ADR-0207 §2).
                runtime.note_frame_request(address.presentation_id, frame.request);
                effects.frame(address, runtime);
            }
            Self::TextSizingInstall(address, source) => {
                runtime.enter(|runtime| {
                    runtime.install_captured_text_sizing_for(address.presentation_id, source);
                });
            }
            Self::TextSizingService(address, source) => {
                runtime.enter(|runtime| {
                    runtime.service_text_sizing_source_for(address.presentation_id, &source);
                });
            }
            Self::TextSizingWithdraw(address, source) => {
                runtime.enter(|runtime| {
                    runtime.withdraw_captured_text_sizing_for(address.presentation_id, &source);
                });
            }
            Self::OpenUrl(address, url) => {
                // `open_url` enters the runtime for the navigation itself. A
                // refusal leaves the stack as it was; the URL's own text stays
                // out of the log, since a link may carry a token.
                if let Err(error) = runtime.open_url(address.presentation_id, &url) {
                    tracing::info!(
                        refusal = error.reason(),
                        ?address,
                        "an opened URL was not opened"
                    );
                }
            }
            Self::SystemBack(address) => {
                let _ = runtime.handle_system_back(address.presentation_id);
            }
            Self::SystemLocation(address, location) => {
                let _ = runtime.handle_system_location(address.presentation_id, &location);
            }
            Self::BackGesture(address, event) => {
                let _ = runtime.handle_back_gesture(address.presentation_id, event);
            }
            Self::Popup(address, id, event) => {
                runtime.handle_popup(address.presentation_id, id, event);
            }
            Self::NativeView(address, id, event) => {
                runtime.handle_native_view(address.presentation_id, id, event);
            }
            Self::MenuBar(address, event) => {
                runtime.handle_menu_bar(address.presentation_id, event);
            }
            Self::MenuEntry(address, id, answer) => {
                if let Some(answer) = answer.upgrade() {
                    answer.set(runtime.is_menu_entry_enabled(address.presentation_id, id));
                }
            }
            Self::Lift(address, press, answer) => {
                if let Some(answer) = answer.upgrade() {
                    answer.set(runtime.lift(address.presentation_id, press));
                }
            }
            Self::TextSizingSettled(address, work, outcome, held) => {
                runtime.enter(|runtime| {
                    runtime.settle_text_sizing(work, outcome);
                });
                // Input accepted meanwhile may have refused the answer: the frame then draws that input.
                if let Some(frame) = held {
                    // Behind the work accepted meanwhile, as any other: input that came first
                    // reaches the frame. Past the callback's budget it stays queued, and the
                    // continuation runs it.
                    let frame = OwnerWork::Runtime(Self::Frame(address, frame));
                    core.state.borrow_mut().queue.push_back(frame);
                }
            }
            Self::Input {
                address,
                surface,
                input,
                reply,
            } => {
                let handled = runtime.enter(|runtime| {
                    runtime.handle_input_on(address.presentation_id, surface, input)
                });
                if let Some(reply) = reply {
                    reply.set(Some(handled));
                }
            }
            Self::Runtime(_, RuntimeOperation::FontsChanged) => {
                runtime.enter(UiRuntime::fonts_changed);
            }
            Self::Runtime(id, RuntimeOperation::Background) => {
                effects.background(id, runtime);
            }
            Self::Runtime(_, RuntimeOperation::FreeRetired) => {
                let _: crate::ui_runtime::Freed = runtime.free_retired();
            }
            Self::Runtime(id, RuntimeOperation::Lifecycle(state)) => {
                effects.runtime_lifecycle(id, state);
                runtime.enter(|runtime| runtime.update_host_lifecycle(state));
            }
            Self::Runtime(_, RuntimeOperation::HostNotice(notice)) => {
                runtime.enter(|runtime| runtime.deliver_host_notice(&notice));
            }
            Self::Runtime(_, RuntimeOperation::Stop) => {
                runtime.enter(UiRuntime::stop_presentations);
            }
            #[cfg(feature = "hot-reload")]
            Self::Runtime(_, RuntimeOperation::Reassemble) => {
                runtime.enter(|runtime| {
                    let mut first = flui_foundation::panic::FirstPanic::new();
                    runtime.perform_reassemble_entered(
                        flui_view::dev_reload::ReassembleImage::Kept,
                        &mut first,
                    );
                    first.resume();
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::{rc::Rc, sync::Arc};

    use flui_foundation::UiRuntimeId;
    use flui_foundation::generation::Generation;
    use flui_foundation::memory::MemoryPressureLevel::{Critical, Moderate};
    use flui_platform::{HostNotice, SystemPreferences};

    use super::{RuntimeOperation, RuntimeWork};
    use crate::owner::SystemPreferencesSnapshot;

    fn runtime(generation: u32) -> UiRuntimeId {
        UiRuntimeId::new_gen(
            0,
            Generation::try_from(NonZeroU32::new(generation).expect("nonzero"))
                .expect("a test generation leaves the reserved bit clear"),
        )
    }

    fn notice(runtime: UiRuntimeId, notice: HostNotice) -> RuntimeWork {
        RuntimeWork::Runtime(runtime, RuntimeOperation::HostNotice(notice))
    }

    fn folds(queued: HostNotice, next: HostNotice) -> bool {
        notice(runtime(1), queued).merge_pending_state(&notice(runtime(1), next))
    }

    fn the_same_pressure_level_queued_twice_folds_into_one() {
        assert!(folds(
            HostNotice::MemoryPressure(Critical),
            HostNotice::MemoryPressure(Critical)
        ));
        assert!(folds(
            HostNotice::MemoryPressure(Moderate),
            HostNotice::MemoryPressure(Moderate)
        ));
    }

    fn different_levels_and_other_notices_each_stay() {
        assert!(!folds(
            HostNotice::MemoryPressure(Moderate),
            HostNotice::MemoryPressure(Critical)
        ));
        assert!(!folds(
            HostNotice::MemoryPressure(Critical),
            HostNotice::Wake
        ));
        assert!(!folds(HostNotice::Wake, HostNotice::Wake));
    }

    fn a_pressure_notice_for_another_runtime_stays() {
        let mut queued = notice(runtime(1), HostNotice::MemoryPressure(Critical));
        assert!(
            !queued.merge_pending_state(&notice(runtime(2), HostNotice::MemoryPressure(Critical)))
        );
    }

    /// Each accepted preference revision is its own delivery: a queued one is
    /// never folded into the next, whatever the next carries, so no input
    /// queued between them can run under values that were not accepted before it.
    fn two_preference_deliveries_for_one_runtime_never_merge() {
        let origin = Rc::new(());
        let delivery = |revision, scale: f64| {
            RuntimeWork::Preferences(
                runtime(1),
                SystemPreferencesSnapshot {
                    origin: Rc::clone(&origin),
                    revision,
                    values: Arc::new(
                        SystemPreferences::default()
                            .with_text_scale(scale)
                            .expect("valid scale"),
                    ),
                },
            )
        };
        for (mut queued, next, label) in [
            (
                delivery(1, 1.0),
                delivery(1, 1.0),
                "the same revision twice",
            ),
            (delivery(1, 1.0), delivery(2, 1.0), "equal values"),
            (delivery(1, 1.0), delivery(2, 2.0), "different values"),
        ] {
            assert!(
                !queued.merge_pending_state(&next),
                "{label}: the second delivery was folded into the first"
            );
        }
    }

    #[test]
    fn queued_work_merging() {
        crate::table_test::run_table(
            "queued_work_merging",
            &[
                (
                    "two_preference_deliveries_for_one_runtime_never_merge",
                    two_preference_deliveries_for_one_runtime_never_merge as fn(),
                ),
                (
                    "the_same_pressure_level_queued_twice_folds_into_one",
                    the_same_pressure_level_queued_twice_folds_into_one as fn(),
                ),
                (
                    "different_levels_and_other_notices_each_stay",
                    different_levels_and_other_notices_each_stay as fn(),
                ),
                (
                    "a_pressure_notice_for_another_runtime_stays",
                    a_pressure_notice_for_another_runtime_stays as fn(),
                ),
            ],
        );
    }
}
