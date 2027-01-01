//! [`TestPlatform`]: what the platform reports to a [`Headless`] tester's window, written by the
//! test (ADR-0400 §4).
//!
//! The counterparts in Flutter 3.50.1's `flutter_test` are `tester.platformDispatcher`'s
//! `*TestValue` setters (`TestPlatformDispatcher`, `window.dart`) and `tester.view`: a write is
//! heard by the runtime at once, as the platform's own report is, and the tree it changes is
//! built by the next frame the test runs. A device's operating system owns these values, so a
//! scenario over a [`Connection`](flui_protocol::client::Connection) cannot write them.

use std::panic::Location;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{AnimationRegistry, MotionOverride};
use flui_foundation::geometry::{Bounds, DevicePixelRatio};
use flui_foundation::inspect::{self, SnapshotError, SnapshotNode, SnapshotQuery};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PressId};
use flui_interaction::focus::FocusManager;
use flui_interaction::ids::InputSurface;
use flui_platform::input::keyboard::KeyEvent;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::input::regions::DeviceInputRegion;
use flui_platform::menu::{MenuBarPicture, MenuEntryId};
use flui_platform::native_view::NativeViewPlacement;
use flui_platform::popup::{PopupArea, PopupEvent, PopupShow};
use flui_platform::text::store::TextStoreStatus;
use flui_platform::{
    BackGestureEvent, Cursor, DisplayId, DragDropEvent, InsetCurve, KeyboardPlacement,
    PlatformInput, PlatformWindow, SessionEndAnswer, SessionEndPhase, SoftKeyboard, SystemNotice,
    SystemPreferences, TargetPlatform, WindowCommand, WindowExecutionState, WindowInsets,
};
use flui_rendering::pipeline::PipelineCell;
use flui_runtime::presentation::{PointerResampling, PointerResamplingError};
use flui_scheduler::PostFrameHandle;
use flui_semantics::SemanticsAnchor;
use flui_semantics::arguments::WrongArguments;
use flui_semantics::platform::AccessibilityActionListener;
use flui_semantics::{ActionOutcome, SemanticsActionInvocation};
use flui_view::__runtime::BuildOwner;
use flui_view::navigation::{NavigationIntent, NavigationRefused, OpenUrlRefused};
use flui_view::{CloseReason, Reactive, WriterSource};

use super::error::TestError;
use super::headless::{Headless, ObservedWindow};
use super::target::Target;
use super::tester::Tester;
use crate::a11y::{A11yTree, ActionRequest, InvokeActionError, NodeId, invoke_semantics_action};
use crate::host::{
    FakeHaptics, HeadlessHost, HeadlessOsDrags, ScriptedClipboard, ScriptedPrimarySelection,
    UnshownFrame,
};
use crate::text_store_host::RecordingTextStoreHost;
use crate::window_commands::AdmitAndApply as _;

/// What the platform reports to a [`Headless`] tester's window, lent by [`Tester::platform`].
///
/// Each write is a step of the tester's journal, delivered through the host's own path for that
/// report, and runs no frame: the runtime hears it at once (a lifecycle listener the change
/// reaches runs inside the write), and what it changes in the tree (a `MediaQuery` reader, an
/// animation's motion) is built by the next [`pump`](Tester::pump), [`pump_for`](Tester::pump_for)
/// or [`settle`](Tester::settle). A write after the test has ended panics as every step then does.
///
/// ```
/// use flui_testing::scenario::{TestWindow, Tester};
/// use flui_widgets::SizedBox;
///
/// let mut t = Tester::mount_unobserved(SizedBox::shrink(), TestWindow::default());
/// t.platform()
///     .set_window_focused(false)
///     .set_window_visible(false);
/// t.pump();
/// t.finish();
/// ```
pub struct TestPlatform<'t, S>
where
    Headless<S>: Target,
{
    tester: &'t mut Tester<Headless<S>>,
}

/// A tree of the window that [`TestPlatform::snapshot`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotTree {
    /// The elements the views mounted, the root scopes of the runtime included: each is named by
    /// its view and links to its render object.
    Elements,
    /// The committed render objects, each linked to the semantics node it contributes to while
    /// semantics is enabled.
    Render,
    /// The layers of the scene last presented. A boundary keeps its id across the frames that
    /// leave it alone.
    Layers,
}

impl<S> std::fmt::Debug for TestPlatform<'_, S>
where
    Headless<S>: Target,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestPlatform")
            .field("window", &self.tester.window())
            .finish_non_exhaustive()
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// The platform of the tester's window, for writing what it reports: the system preferences,
    /// the motion policy, window focus, visibility, close and quit requests, session end, and
    /// mobile background/foreground transitions.
    pub fn platform(&mut self) -> TestPlatform<'_, S> {
        TestPlatform { tester: self }
    }
}

impl<S> TestPlatform<'_, S>
where
    Headless<S>: Target,
{
    /// Report `values` as the host's next system-preference revision, as its preference source
    /// delivers one (ADR-0172): the text scale, the motion preference, high contrast, the accent
    /// colour, the locales and the gesture timing the window's `MediaQuery` and recognizers read.
    /// The counterpart in Flutter 3.50.1 is `platformDispatcher.textScaleFactorTestValue`,
    /// `accessibilityFeaturesTestValue`, `localesTestValue` and their kin, one value each.
    ///
    /// # Panics
    ///
    /// With the first failure of the application code the change notifies, or when the test has
    /// ended.
    #[track_caller]
    pub fn set_system_preferences(&mut self, values: SystemPreferences) -> &mut Self {
        self.report("platform.set_system_preferences", |host| {
            host.set_system_preferences(values);
        })
    }

    /// Apply `motion` as the application's motion policy over the platform's motion preference,
    /// as `AppConfig::motion_override` does at launch: a running animation and the window's
    /// `MediaQuery` take it at the next frame.
    ///
    /// # Panics
    ///
    /// With the first failure of the application code the change notifies, after the runtime
    /// has committed the policy, or when the test has ended.
    #[track_caller]
    pub fn set_motion(&mut self, motion: MotionOverride) -> &mut Self {
        self.report("platform.set_motion", |host| {
            host.set_motion_override(motion);
        })
    }

    /// From now on the system answers each size of text by itself, as Android does, and answers it at the size
    /// that was asked for ([`HeadlessHost::script_text_sizing`]): text whose size nobody has the answer of waits.
    ///
    /// # Panics
    ///
    /// When it was called before, or when the test has ended.
    #[track_caller]
    pub fn answer_each_text_size(&mut self) -> &mut Self {
        self.report("platform.answer_each_text_size", |host| {
            let _ = host.script_text_sizing(host.primary_window());
        })
    }

    /// A face that comes while the application runs: the one in `bytes` is added to those text is
    /// shaped with ([`HeadlessHost::register_font`]).
    ///
    /// # Panics
    ///
    /// Where the bytes hold no face, or when the test has ended.
    #[track_caller]
    pub fn register_font(&mut self, bytes: &'static [u8]) -> &mut Self {
        self.report("platform.register_font", |host| {
            host.register_font(bytes);
        })
    }

    /// Report the window focused (`true`) or not, as a backend's focus callback does: its
    /// lifecycle becomes `Inactive` while it shows, and `Resumed` when it is focused again. What
    /// else a lost focus releases is the host's (`HeadlessHost::set_window_focused`).
    ///
    /// # Panics
    ///
    /// With the first failure of a lifecycle listener, or when the test has ended.
    #[track_caller]
    pub fn set_window_focused(&mut self, focused: bool) -> &mut Self {
        self.report("platform.set_window_focused", |host| {
            host.set_window_focused(focused);
        })
    }

    /// Report the window shown (`true`) or hidden, minimized or fully covered, as a backend's
    /// visibility callback does: its lifecycle becomes `Hidden`, and `Inactive` when it shows
    /// again while unfocused. What else hiding changes is the host's
    /// (`HeadlessHost::set_window_visible`).
    ///
    /// # Panics
    ///
    /// With the first failure of a lifecycle listener, or when the test has ended.
    #[track_caller]
    pub fn set_window_visible(&mut self, visible: bool) -> &mut Self {
        self.report("platform.set_window_visible", |host| {
            host.set_window_visible(visible);
        })
    }

    /// Report whether the window system keeps the window off screen (covered,
    /// locked, or backgrounded), as [`HeadlessHost::set_window_occluded`] does.
    #[track_caller]
    pub fn set_window_occluded(&mut self, occluded: bool) -> &mut Self {
        self.report("platform.set_window_occluded", |host| {
            let window = host.primary_window();
            host.set_window_occluded(window, occluded);
        })
    }

    /// Report the window's execution state (`Running`, `Paused`, `Detached`),
    /// as [`HeadlessHost::set_window_execution`] does.
    #[track_caller]
    pub fn set_window_execution(&mut self, execution: WindowExecutionState) -> &mut Self {
        self.report("platform.set_window_execution", |host| {
            let window = host.primary_window();
            host.set_window_execution(window, execution);
        })
    }

    /// Deliver `notice` (`Sleep`, `Wake`, `SessionLocked`, `SessionUnlocked`,
    /// `MemoryPressure`) to every subscriber of the application.
    #[track_caller]
    pub fn notify(&mut self, notice: SystemNotice) -> &mut Self {
        self.report("platform.notify", |host| {
            host.notify(notice);
        })
    }

    /// Report `insets` (safe area, keyboard, system gesture regions) covering
    /// the window, as [`HeadlessHost::set_window_insets`] does.
    #[track_caller]
    pub fn set_window_insets(&mut self, insets: WindowInsets) -> &mut Self {
        self.report("platform.set_window_insets", |host| {
            let window = host.primary_window();
            host.set_window_insets(window, insets);
        })
    }

    /// Start moving the window's soft keyboard to `placement` over `duration`
    /// on `curve`, returning the reported [`SoftKeyboard`].
    #[track_caller]
    pub fn move_keyboard(
        &mut self,
        placement: KeyboardPlacement,
        duration: Duration,
        curve: InsetCurve,
    ) -> SoftKeyboard {
        self.query("platform.move_keyboard", |host| {
            let window = host.primary_window();
            host.move_keyboard(window, placement, duration, curve)
        })
    }

    /// Report a display scale change (`DevicePixelRatio`) to the window.
    #[track_caller]
    pub fn set_scale_factor(&mut self, scale_factor: DevicePixelRatio) -> &mut Self {
        self.report("platform.set_scale_factor", |host| {
            let window = host.primary_window();
            host.set_scale_factor(window, scale_factor);
        })
    }

    /// Ask the window to close with `reason` (running close guards and
    /// lifecycle listeners), returning `true` when the window closed.
    #[track_caller]
    pub fn request_close(&mut self, reason: CloseReason) -> bool {
        self.query("platform.request_close", |host| {
            let window = host.primary_window();
            host.request_close(window, reason)
        })
    }

    /// Whether the tester's window has closed.
    #[track_caller]
    pub fn is_closed(&mut self) -> bool {
        self.query("platform.is_closed", |host| {
            let window = host.primary_window();
            host.is_closed(window)
        })
    }

    /// The user quits the application, as `AppHandle::request_quit` and AppKit's Dock Quit ask
    /// it (ADR-0350 §1): the frame after asks the window, as for a programmatic close; a refusal
    /// its guard records defers the quit until the hold is released, a refusal without one
    /// cancels it, and a quit nothing holds closes the window and writes what the documents
    /// published.
    #[track_caller]
    pub fn request_quit(&mut self) -> &mut Self {
        self.report("platform.request_quit", |host| {
            host.request_quit();
        })
    }

    /// The operating system ends the user's session, as the platform the window names does it
    /// ([`HeadlessHost::end_session`]): on a desktop the session-ended notice reaches the
    /// application, the window commits its composition and closes past every hold, and what the
    /// documents published is written; on a phone the notice and the write leave the window open.
    /// In a window that plays a browser's page ([`TestWindow::in_browser`](super::TestWindow::in_browser)),
    /// the notice alone reaches the application and the window stays open.
    #[track_caller]
    pub fn end_session(&mut self) -> SessionEndAnswer {
        self.query("platform.end_session", |host| {
            host.end_session(SessionEndPhase::Ending)
        })
    }

    /// The application leaves the screen on a phone, in the order Android and UIKit report it:
    /// the window loses focus, its execution is suspended, it is hidden, and then the session's
    /// end is announced once for the trip (ADR-0350 §2). The window stays open;
    /// [`foreground`](Self::foreground) brings it back.
    ///
    /// # Errors
    ///
    /// [`TestError::NotAPhone`] for a window that names no phone (only Android and iOS outside a
    /// browser leave the screen this way), [`TestError::InBackground`] while the application is
    /// already in the background, or [`TestError::Agent`] once the test has ended.
    #[track_caller]
    pub fn try_background(&mut self) -> Result<SessionEndAnswer, TestError> {
        let (step, _running) = self.tester.begin("platform.background", Location::caller());
        self.check_phone(&step)?;
        if self.tester.connection().in_background() {
            return Err(TestError::InBackground {
                diagnosis: Box::new(self.tester.diagnosis(&step, Vec::new(), Vec::new())),
            });
        }
        let mut first = FirstPanic::new();
        let answer = match self.tester.connection_of_step().host_mut() {
            Ok(host) => {
                let window = host.primary_window();
                first.contain(|| host.set_window_focused(false));
                first.contain(|| {
                    host.set_window_execution(window, WindowExecutionState::Suspended);
                });
                first.contain(|| host.set_window_visible(false));
                first.contain(|| host.end_session(SessionEndPhase::Ending))
            }
            Err(error) => return Err(self.tester.failed(&step, error)),
        };
        self.tester.connection_of_step().set_in_background(true);
        first.resume();
        let answer = answer.expect("BUG: end_session returned when no step panicked");
        Ok(self.tester.returned(&step, answer))
    }

    /// [`try_background`](Self::try_background), panicking at its caller with its refusal.
    ///
    /// # Panics
    ///
    /// When `try_background` refuses, or with the first panic of a notice subscriber or write.
    #[track_caller]
    pub fn background(&mut self) -> SessionEndAnswer {
        let result = self.try_background();
        self.tester.raised(result)
    }

    /// The application comes back to the screen on a phone, in the order Android and UIKit
    /// report it: the window is shown, its execution runs again, and it takes focus.
    ///
    /// # Errors
    ///
    /// [`TestError::NotAPhone`] for a window that names no phone, [`TestError::InForeground`]
    /// when the application is not in the background, or [`TestError::Agent`] once the test has
    /// ended.
    #[track_caller]
    pub fn try_foreground(&mut self) -> Result<(), TestError> {
        let (step, _running) = self.tester.begin("platform.foreground", Location::caller());
        self.check_phone(&step)?;
        if !self.tester.connection().in_background() {
            return Err(TestError::InForeground {
                diagnosis: Box::new(self.tester.diagnosis(&step, Vec::new(), Vec::new())),
            });
        }
        let mut first = FirstPanic::new();
        match self.tester.connection_of_step().host_mut() {
            Ok(host) => {
                let window = host.primary_window();
                first.contain(|| host.set_window_visible(true));
                first.contain(|| {
                    host.set_window_execution(window, WindowExecutionState::Running);
                });
                first.contain(|| host.set_window_focused(true));
            }
            Err(error) => return Err(self.tester.failed(&step, error)),
        }
        self.tester.connection_of_step().set_in_background(false);
        first.resume();
        self.tester.returned(&step, ());
        Ok(())
    }

    /// [`try_foreground`](Self::try_foreground), panicking at its caller with its refusal.
    ///
    /// # Panics
    ///
    /// When `try_foreground` refuses.
    #[track_caller]
    pub fn foreground(&mut self) {
        let result = self.try_foreground();
        self.tester.raised(result);
    }

    fn check_phone(&mut self, step: &super::Step) -> Result<(), TestError> {
        let platform = self.tester.connection().platform();
        let in_browser = self.tester.connection().in_browser();
        match platform {
            Some(TargetPlatform::Android | TargetPlatform::iOS) if !in_browser => Ok(()),
            other => Err(TestError::NotAPhone {
                platform: other.unwrap_or(TargetPlatform::Unknown),
                diagnosis: Box::new(self.tester.diagnosis(step, Vec::new(), Vec::new())),
            }),
        }
    }

    /// The user goes back with the system's own gesture or button (Android's Back, a browser's),
    /// answering whether the window took it: where it did not, the system leaves the application.
    /// The page it pops is built by the next frame.
    #[track_caller]
    pub fn system_back(&mut self) -> bool {
        self.query("platform.system_back", |host| {
            host.simulate_system_back(host.primary_window())
        })
    }

    /// One report of a predictive Back under way, as the system sends each while the finger moves;
    /// whether the window took it. The next frame shows the page where the report puts it.
    #[track_caller]
    pub fn back_gesture(&mut self, event: BackGestureEvent) -> bool {
        self.query("platform.back_gesture", |host| {
            host.simulate_back_gesture(host.primary_window(), event)
        })
    }

    /// The registry the window's frames tick, which `AnimationRegistryScope` gives the widgets: a
    /// controller the test owns is built on it to run with the window, and it counts what is
    /// registered.
    ///
    /// ```
    /// use std::rc::Rc;
    /// use std::time::Duration;
    ///
    /// use flui_animation::{Animation as _, AnimationController};
    /// use flui_testing::scenario::Tester;
    /// use flui_widgets::{FadeTransition, SizedBox};
    ///
    /// let mut t = Tester::mount(SizedBox::shrink());
    /// let fade = AnimationController::builder(Duration::from_millis(100))
    ///     .build_on(Some(&t.platform().animation_registry()));
    /// let opacity = Rc::new(fade.controller().clone());
    /// t.replace_root(FadeTransition::new(opacity).child(SizedBox::shrink()));
    /// fade.controller().forward()?;
    /// t.settle();
    /// assert_eq!(fade.controller().value(), 1.0);
    /// t.finish();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[track_caller]
    pub fn animation_registry(&mut self) -> AnimationRegistry {
        self.query("platform.animation_registry", |host| {
            host.ui_runtime().animation_registry()
        })
    }

    /// The window's post-frame queue, where a widget's state schedules what must run once the frame
    /// has its geometry: a test puts a callback of its own there beside the widgets'.
    #[track_caller]
    pub fn post_frame_handle(&mut self) -> PostFrameHandle {
        self.query("platform.post_frame_handle", |host| {
            host.post_frame_handle()
        })
    }

    /// The render pipeline of the window, for the fault a test plants there, such as a withdrawn
    /// layout or an exhausted supply of semantics identities. What a frame produced is read from
    /// [`Tester::frame`](super::Tester::frame).
    #[track_caller]
    pub fn pipeline_owner(&mut self) -> PipelineCell {
        self.query("platform.pipeline_owner", |host| {
            host.ui_runtime()
                .widgets()
                .pipeline_owner()
                .expect("BUG: a mounted window has a pipeline")
        })
    }

    /// A typed snapshot of one of the window's trees, its facts and fields kept as values and its
    /// nodes linked across the trees. The same trees as an agent reads them, in text, are
    /// [`Tester::inspect_widget_tree`](super::Tester::inspect_widget_tree) and
    /// [`Tester::inspect_render_tree`](super::Tester::inspect_render_tree).
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Gone`] when the query starts at a node that has left the tree, and
    /// [`SnapshotError::Empty`] when the window has no such tree yet.
    #[track_caller]
    pub fn snapshot(
        &mut self,
        tree: SnapshotTree,
        query: SnapshotQuery,
    ) -> Result<SnapshotNode, SnapshotError> {
        self.query("platform.snapshot", |host| match tree {
            SnapshotTree::Elements => host.ui_runtime().widgets().inspect_elements(query),
            SnapshotTree::Render => host
                .ui_runtime()
                .widgets()
                .pipeline_owner()
                .ok_or(SnapshotError::Empty)?
                .inspect_render(query),
            SnapshotTree::Layers => {
                inspect::snapshot(host.sink().version().ok_or(SnapshotError::Empty)?, query)
            }
        })
    }

    /// Hands `plant` the owner of the window's builds, for the fault a test plants there before the
    /// widgets under test are mounted, such as a request for a frame that fails or a post-frame
    /// queue that refuses.
    #[track_caller]
    pub fn with_build_owner<R>(&mut self, plant: impl FnOnce(&mut BuildOwner) -> R) -> R {
        self.query("platform.with_build_owner", |host| {
            host.ui_runtime().widgets().with_build_owner_mut(plant)
        })
    }

    /// The signals of the window's tree: a test makes one here, hands it to the widgets, and reads
    /// who reads it. Written through [`writer`](Self::writer). A signal the test need not inspect
    /// is a [`SharedSignal`](crate::fixture::SharedSignal).
    #[track_caller]
    pub fn signals(&mut self) -> Reactive {
        self.query("platform.signals", |host| {
            host.ui_runtime()
                .widgets()
                .with_build_owner(|owner| owner.signal_graph().clone())
        })
    }

    /// What writes the [`signals`](Self::signals) of the window's tree outside any widget.
    #[track_caller]
    pub fn writer(&mut self) -> WriterSource {
        self.query("platform.writer", |host| {
            host.ui_runtime()
                .widgets()
                .with_build_owner(flui_view::__runtime::BuildOwner::writer_source)
        })
    }

    /// What a hot reload asks of the window once the new code is in: the next
    /// [`pump`](Tester::pump) builds, lays out and paints the whole tree anew, the state kept.
    #[track_caller]
    pub fn hot_reload(&mut self) -> &mut Self {
        self.report("platform.hot_reload", |host| {
            host.ui_runtime()
                .command_sender()
                .request_reassemble()
                .expect("BUG: a mounted window takes commands");
        })
    }

    /// Makes the window collect semantics from its next frame, as when assistive technology
    /// connects. A window with an agent collects them from its first, for the agent to read.
    #[track_caller]
    pub fn enable_semantics(&mut self) -> &mut Self {
        self.report("platform.enable_semantics", |host| host.enable_semantics())
    }

    /// Leaves the next `frames` frames unshown for the reason `how` names, as a surface does that
    /// cannot take them: each renders, the window goes on showing what it showed, and the
    /// application recovers as `how` says. 0 shows every frame again.
    #[track_caller]
    pub fn leave_unshown(&mut self, frames: u32, how: UnshownFrame) -> &mut Self {
        self.report("platform.leave_unshown", |host| {
            host.leave_unshown(frames, how);
        })
    }

    /// How many times a frame goes back to build the rows its lists ask for before it leaves the
    /// rest to the next frame. A frame of the window takes as many as it needs of a large number.
    #[track_caller]
    pub fn set_lazy_passes(&mut self, passes: usize) -> &mut Self {
        self.report("platform.set_lazy_passes", |host| {
            host.ui_runtime()
                .widgets()
                .with_build_owner_mut(|owner| owner.set_lazy_band_pass_budget_for_test(passes));
        })
    }

    /// Keep background work from here on, such as the decode of an image, queued until
    /// [`release_background`](Self::release_background): a frame between shows what waits for it.
    #[track_caller]
    pub fn hold_background(&mut self) -> &mut Self {
        self.report("platform.hold_background", |host| {
            host.hold_background();
        })
    }

    /// Let the work [`hold_background`](Self::hold_background) kept go on.
    #[track_caller]
    pub fn release_background(&mut self) -> &mut Self {
        self.report("platform.release_background", |host| {
            host.release_background();
        })
    }

    /// How many pieces of background work are queued or running.
    #[track_caller]
    pub fn pending_background(&mut self) -> usize {
        self.query("platform.pending_background", |host| {
            host.pending_background()
        })
    }

    /// The focus manager of the window: which node has the focus, and every move of it as it
    /// happens. A key reaches it through
    /// [`Tester::press_keys`] or [`key`](Self::key).
    #[track_caller]
    pub fn focus_manager(&mut self) -> Rc<FocusManager> {
        self.query("platform.focus_manager", |host| {
            host.ui_runtime()
                .widgets()
                .with_build_owner(flui_view::__runtime::BuildOwner::focus_manager)
        })
    }

    /// Whether the window has told the platform that it takes the next Back, which decides whose
    /// preview a predictive Back shows.
    #[track_caller]
    pub fn handles_back(&mut self) -> bool {
        self.query("platform.handles_back", |host| {
            host.window().system_navigation_state().handles_back
        })
    }

    /// Hand `intent` to the window's URL owner, the outermost `Router` of its tree, as the
    /// platform does for its own navigation (ADR-0330 §5). The next frame builds what it changed.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused`]: the tree has no `Router`, the window closed, or the Router refused.
    #[track_caller]
    pub fn navigate(&mut self, intent: NavigationIntent) -> Result<(), NavigationRefused> {
        self.query("platform.navigate", |host| {
            host.navigate(host.primary_window(), intent)
        })
    }

    /// Open `url` in the running application, as a click on a link in another program does. The
    /// next frame builds the page it leads to.
    ///
    /// # Errors
    ///
    /// [`OpenUrlRefused`]: the application does not [declare](super::TestWindow::opens) the URL,
    /// or its Router refused the page.
    #[track_caller]
    pub fn open_url(&mut self, url: &str) -> Result<(), OpenUrlRefused> {
        self.query("platform.open_url", |host| {
            host.open_url(host.primary_window(), url)
        })
    }

    /// The [`Cursor`] the window last asked the platform to display.
    #[track_caller]
    pub fn cursor(&mut self) -> Cursor {
        self.query("platform.cursor", |host| host.window().cursor())
    }

    /// The scripted clipboard handed to the window's widgets.
    #[track_caller]
    pub fn clipboard(&mut self) -> ScriptedClipboard {
        self.query("platform.clipboard", |host| host.clipboard())
    }

    /// The scripted primary selection handed to the window's widgets.
    #[track_caller]
    pub fn primary_selection(&mut self) -> ScriptedPrimarySelection {
        self.query("platform.primary_selection", |host| {
            host.primary_selection()
        })
    }

    /// The drags the window handed the operating system, and how the test ends them.
    #[track_caller]
    pub fn os_drags(&mut self) -> Rc<HeadlessOsDrags> {
        self.query("platform.os_drags", |host| {
            Rc::clone(host.window().os_drags())
        })
    }

    /// The actuator the window plays haptics on: every request it was handed, and its answer.
    #[track_caller]
    pub fn haptics(&mut self) -> Rc<FakeHaptics> {
        self.query("platform.haptics", |host| {
            Rc::clone(host.window().haptic_actuator())
        })
    }

    /// Whether the window keeps its screen on, as the platform was last told.
    #[track_caller]
    pub fn keeps_screen_on(&mut self) -> bool {
        self.query("platform.keeps_screen_on", |host| {
            host.window().keeps_screen_on()
        })
    }

    /// Whether the window says that closing it would lose work, as
    /// [`HeadlessWindow::marks_unsaved_work`](crate::host::HeadlessWindow::marks_unsaved_work)
    /// answers.
    #[track_caller]
    pub fn marks_unsaved_work(&mut self) -> bool {
        self.query("platform.marks_unsaved_work", |host| {
            host.window().marks_unsaved_work()
        })
    }

    /// The system puts the window in `mode`, as the user asks it to, as
    /// [`HeadlessHost::set_window_mode`] does.
    #[track_caller]
    pub fn set_window_mode(&mut self, mode: flui_platform::WindowMode) -> &mut Self {
        self.report("platform.set_window_mode", |host| {
            let window = host.primary_window();
            host.set_window_mode(window, mode);
        })
    }

    /// The application gives its window `frame`: the system's title bar, one of its own, or none.
    /// The widgets hear of it in the next frame.
    #[track_caller]
    pub fn set_window_frame(&mut self, frame: flui_platform::WindowFrame) -> &mut Self {
        self.report("platform.set_window_frame", |host| {
            host.window()
                .admit_and_apply(WindowCommand::SetFrame(frame))
                .expect("BUG: a headless window takes every frame");
        })
    }

    /// The mode the window stands in.
    #[track_caller]
    pub fn window_mode(&mut self) -> flui_platform::WindowMode {
        self.query("platform.window_mode", |host| host.window().state().mode)
    }

    /// The orientation the window holds its screen in, as the platform was last
    /// told; `None` where the screen turns with the device.
    #[track_caller]
    pub fn held_orientation(&mut self) -> Option<flui_platform::ScreenOrientation> {
        self.query("platform.held_orientation", |host| {
            host.window().held_orientation()
        })
    }

    /// Hand the window one raw `input` event, as its host does for an event of the system: a key
    /// with the layout, the locks and the composition state the test gives it, a pointer sample
    /// at a time of its own. No frame runs and the pointer or key is not let go at the test's
    /// end. A test of what the user does acts through the [`Tester`]; this is for what those
    /// verbs cannot say.
    #[track_caller]
    pub fn deliver(&mut self, input: PlatformInput) -> &mut Self {
        self.report("platform.deliver", |host| host.dispatch(input))
    }

    /// The system's own drag gesture completes on `press`, as UIKit's lift does after its
    /// delay, whatever the clock of a long press says. Whether a drag left with it. The press is
    /// one [delivered](Self::deliver) with its id, and
    /// [`os_drags`](Self::os_drags) says that sessions
    /// [start at the lift](HeadlessOsDrags::start_at_the_lift).
    #[track_caller]
    pub fn lift_press(&mut self, press: PressId) -> bool {
        self.query("platform.lift_press", |host| {
            host.lift_press(host.primary_window(), press)
        })
    }

    /// Hand the window one pointer `event` as it is written: the device, the time and the samples
    /// of the event are the test's own, for what no path of a
    /// [`Gesture`](super::gesture::Gesture) reports, such as a coalesced sample or a pan-zoom that
    /// begins twice. No frame runs, and what the event presses is not let go at the test's end.
    #[track_caller]
    pub fn pointer(&mut self, event: PointerEvent) -> &mut Self {
        self.deliver(PlatformInput::Pointer(event))
    }

    /// The pointer leaves the window: every region it hovers hears its exit, and the cursor is the
    /// platform's own again.
    #[track_caller]
    pub fn pointer_left(&mut self) -> &mut Self {
        self.report("platform.pointer_left", |host| host.dispatch_hover_left())
    }

    /// Every set of input regions the window handed the platform, in device pixels and the order
    /// they were handed over: one for each change, and none for a frame that changed nothing.
    #[track_caller]
    pub fn input_regions(&mut self) -> Vec<Vec<DeviceInputRegion>> {
        self.query("platform.input_regions", |host| {
            host.window().input_region_updates()
        })
    }

    /// Move the window to `display` at its current scale, or to one the platform cannot name.
    #[track_caller]
    pub fn move_to_display(&mut self, display: Option<DisplayId>) -> &mut Self {
        self.report("platform.move_to_display", |host| {
            let window = host.primary_window();
            host.move_to_display(window, display);
        })
    }

    /// Hand the window one key event, as its host does, and whether the application took it: the
    /// platform answers itself a key that nothing took. No frame runs, and a key pressed so is
    /// not let go at the test's end; [`Tester::press_keys`] is what the user does.
    #[track_caller]
    pub fn key(&mut self, event: KeyEvent) -> bool {
        self.query("platform.key", |host| host.dispatch_key(event))
    }

    /// The menus the window has in the system's menu bar; `None` where that shows its standard
    /// ones alone, or [there is no such bar](super::TestWindow::system_menu_bar).
    #[track_caller]
    pub fn menu_bar(&mut self) -> Option<MenuBarPicture> {
        self.query("platform.menu_bar", |host| host.window().menu_bar())
    }

    /// Go to the system's menu bar, as the user does with the pointer or a key of the system.
    #[track_caller]
    pub fn open_menu_bar(&mut self) -> &mut Self {
        self.report("platform.open_menu_bar", |host| {
            host.menu_bar_opened(host.primary_window());
        })
    }

    /// Whether the bar would show the entry `id` as one that can be chosen, asked now.
    #[track_caller]
    pub fn is_menu_entry_enabled(&mut self, id: MenuEntryId) -> bool {
        self.query("platform.is_menu_entry_enabled", |host| {
            host.is_menu_entry_enabled(host.primary_window(), id)
        })
    }

    /// Choose the entry `id` of the bar, though it may be off or gone: a system that shows a
    /// menu can answer late. The next frame shows what it did.
    #[track_caller]
    pub fn choose_menu_entry(&mut self, id: MenuEntryId) -> &mut Self {
        self.report("platform.choose_menu_entry", |host| {
            host.choose_menu_entry(host.primary_window(), id);
        })
    }

    /// The native views the window shows, back to front, each where the frame on the screen leaves
    /// its hole, in device pixels. Empty where the system
    /// [shows no such views](super::TestWindow::native_views).
    #[track_caller]
    pub fn native_views(&mut self) -> Vec<NativeViewPlacement> {
        self.query("platform.native_views", |host| host.window().native_views())
    }

    /// The popups of the window on surfaces of their own, in the order they opened, each as it
    /// was last asked for. Empty where the window system
    /// [offers no such surfaces](super::TestWindow::popups).
    #[track_caller]
    pub fn popups(&mut self) -> Vec<PopupShow> {
        self.query("platform.popups", |host| host.window().popups())
    }

    /// Change the area around the window its popups may go to, as when the window comes to
    /// another monitor or a dock takes a part of this one. The next frame reads it.
    #[track_caller]
    pub fn set_popup_area(&mut self, area: PopupArea) -> &mut Self {
        self.report("platform.set_popup_area", |host| {
            host.set_popup_area(host.primary_window(), area);
        })
    }

    /// Report what the window system made of `popup`: it gave it a place, or took it off the
    /// screen. A popup the window does not show has nothing to report.
    #[track_caller]
    pub fn report_popup(&mut self, popup: PopupId, event: PopupEvent) -> &mut Self {
        self.report("platform.report_popup", |host| {
            host.report_popup(host.primary_window(), popup, event);
        })
    }

    /// Hand `popup` one raw `input` event, a pointer's in the coordinates of the popup's own
    /// surface; otherwise as [`Self::deliver`]. A popup that has not been placed yet, or has
    /// gone, takes none.
    #[track_caller]
    pub fn deliver_to_popup(&mut self, popup: PopupId, input: PlatformInput) -> &mut Self {
        self.report("platform.deliver_to_popup", |host| {
            host.dispatch_on(InputSurface::Popup(popup), input);
        })
    }

    /// Set how the window's presentation times its pointer moves.
    ///
    /// # Errors
    ///
    /// [`PointerResamplingError`]: a pointer is down in the window and `policy` is not the one
    /// it went down under.
    #[track_caller]
    pub fn set_pointer_resampling(
        &mut self,
        policy: PointerResampling,
    ) -> Result<(), PointerResamplingError> {
        self.query("platform.set_pointer_resampling", |host| {
            host.set_pointer_resampling(host.primary_window(), policy)
        })
    }

    /// Where the platform's accessibility adapter sends what assistive technology asks for: any
    /// thread may call it, also after the window has gone, and the window's next frame applies
    /// the request. [`Tester::semantics_action`] addresses a node by a find and waits for the
    /// answer; this is for what an adapter does and that verb cannot, a stale node included.
    #[track_caller]
    pub fn accessibility_listener(&mut self) -> AccessibilityActionListener {
        self.query("platform.accessibility_listener", |host| {
            host.accessibility_action_listener()
                .expect("BUG: a window registers its accessibility listener as it opens")
        })
    }

    /// The text services the input method reads and edits the focused field through: which field's
    /// store they serve, and every call the window made on them.
    ///
    /// # Panics
    ///
    /// Unless the window was made with [`TestWindow::text_services`](super::TestWindow::text_services):
    /// any other window is told the text, and asks for none.
    #[track_caller]
    pub fn text_services(&mut self) -> Rc<RecordingTextStoreHost> {
        self.query("platform.text_services", |host| {
            host.text_store_host().cloned()
        })
        .expect("the window has no text services: make it with `TestWindow::text_services`")
    }

    /// Whether the window has told the platform that a text field takes input, which shows a
    /// phone's keyboard and turns an input method on.
    #[track_caller]
    pub fn takes_text(&mut self) -> bool {
        self.query("platform.takes_text", |host| {
            if let Some(services) = host.text_store_host() {
                return services.focused_store().is_some();
            }
            let calls = host.window().ime_allowed_calls();
            calls.is_some_and(|calls| calls.last() == Some(&true))
        })
    }

    /// What the window last told the platform of the text field that takes input: whether its text is
    /// secret, whether it holds one line, and what it asks of the keyboard and the input method;
    /// `None` before any field took input.
    #[track_caller]
    pub fn text_field_status(&mut self) -> Option<TextStoreStatus> {
        self.query("platform.text_field_status", |host| {
            if let Some(services) = host.text_store_host() {
                return services.focused_store().map(|store| store.status());
            }
            host.window().ime_field_statuses()?.pop()
        })
    }

    /// Where the window last told the input method that the caret stands, which is where the
    /// candidates of a composition open, in the window's logical pixels; `None` before a field took
    /// input, and always under [`TestWindow::text_services`](super::TestWindow::text_services),
    /// whose input method asks the field's store for the place.
    #[track_caller]
    pub fn text_caret_area(&mut self) -> Option<Bounds<f64>> {
        self.query("platform.text_caret_area", |host| {
            host.window().ime_cursor_areas()?.pop()
        })
    }

    /// Deliver an external OS drag-and-drop `event` (`Entered`, `Moved`,
    /// `Dropped`, `Left`) to the window.
    #[track_caller]
    pub fn dispatch_drag_drop(&mut self, event: DragDropEvent) -> &mut Self {
        self.report("platform.dispatch_drag_drop", |host| {
            host.dispatch(PlatformInput::DragDrop(event));
        })
    }

    /// One step of the journal that hands `write` the host, or fails as a step after the end.
    #[track_caller]
    fn report(&mut self, verb: &'static str, write: impl FnOnce(&mut HeadlessHost)) -> &mut Self {
        self.query(verb, write);
        self
    }

    /// One step of the journal that runs `read_or_write` on the host and returns its value.
    #[track_caller]
    fn query<R>(
        &mut self,
        verb: &'static str,
        read_or_write: impl FnOnce(&mut HeadlessHost) -> R,
    ) -> R {
        let (step, _running) = self.tester.begin(verb, Location::caller());
        let outcome = match self.tester.connection_of_step().host_mut() {
            Ok(host) => read_or_write(host),
            Err(error) => {
                let error = self.tester.failed(&step, error);
                self.tester.raise(error)
            }
        };
        self.tester.returned(&step, ());
        outcome
    }
}

impl TestPlatform<'_, ObservedWindow> {
    /// The accessibility tree the window last published to the platform's accessibility adapter,
    /// every update of it folded in: what a screen reader is told, in AccessKit's own terms. A
    /// [`Node`](flui_protocol::tree::Node) carries what an agent acts on; this is for the rest, such as a live
    /// region, a placeholder or an invalid state. A frame publishes what it changed, so the tree is
    /// that of the last frame. A window with no agent collects no semantics and has none to read.
    #[track_caller]
    pub fn accessibility_tree(&mut self) -> A11yTree {
        self.query("platform.accessibility_tree", |host| {
            host.published_a11y_tree(host.primary_window())
                .expect("BUG: a window with an agent has published its semantics")
        })
    }

    /// The nodes a widget names with `anchor` ([`Semantics::anchor`](flui_widgets::Semantics::anchor)),
    /// by the identifiers [`accessibility_tree`](Self::accessibility_tree) gives them: how a test
    /// finds the node that stands for a widget and not for a label. Empty while no addressable
    /// node declares the anchor.
    #[track_caller]
    pub fn accessibility_nodes_named_by(&mut self, anchor: &SemanticsAnchor) -> Vec<NodeId> {
        self.query("platform.accessibility_nodes_named_by", |host| {
            let pipeline = host
                .ui_runtime()
                .widgets()
                .pipeline_owner()
                .expect("BUG: a mounted window has a pipeline");
            pipeline.with(|owner| {
                owner.semantics_owner().map_or_default(|semantics| {
                    semantics
                        .tree()
                        .iter()
                        .filter(|(_, node)| node.config().anchors().contains(anchor))
                        .filter_map(|(_, node)| node.accessibility_id())
                        .map(|identity| NodeId(identity.as_u64()))
                        .collect()
                })
            })
        })
    }

    /// Look up what `request` asks for, to run it later with
    /// [`run_accessibility_action`](Self::run_accessibility_action): an action asked for while its
    /// node offered it, and run once the application has changed, or removed, what it acts on.
    ///
    /// # Errors
    ///
    /// As [`accessibility_action`](Self::accessibility_action).
    #[track_caller]
    pub fn resolve_accessibility_action(
        &mut self,
        request: &ActionRequest,
    ) -> Result<SemanticsActionInvocation, InvokeActionError> {
        self.query("platform.resolve_accessibility_action", |host| {
            let pipeline = host
                .ui_runtime()
                .widgets()
                .pipeline_owner()
                .expect("BUG: a mounted window has a pipeline");
            pipeline.with(|owner| {
                let request = owner.decode_semantics_action(request)?;
                Ok(owner.resolve_semantics_action(request)?)
            })
        })
    }

    /// Run an action [resolved](Self::resolve_accessibility_action) before, on the owner's turn, and
    /// what came of it. No frame has run when this returns. It is the handler alone: the tap regions
    /// of the window, which [`accessibility_action`](Self::accessibility_action) tells of a click, hear
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`]: the request gave the action values it does not take, and nothing was done.
    #[track_caller]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test holds the invocation between its lookup and its run, which the window's one door does in one step"
    )]
    pub fn run_accessibility_action(
        &mut self,
        action: SemanticsActionInvocation,
    ) -> Result<ActionOutcome, WrongArguments> {
        self.query("platform.run_accessibility_action", |host| {
            host.enter(|_| action.invoke())
        })
    }

    /// Move the screen reader's cursor to `node` of the [tree](Self::accessibility_tree), or off it
    /// for `None`, as VoiceOver or TalkBack reports it. The subtrees it left and entered hear of it
    /// at the next frame.
    #[track_caller]
    pub fn move_assistive_focus(&mut self, node: Option<NodeId>) {
        self.query("platform.move_assistive_focus", |host| {
            host.move_assistive_focus(node);
        });
    }

    /// Hand the window one request of assistive technology for a node of its
    /// [tree](Self::accessibility_tree), and what came of it. The handler has run when this
    /// returns, and no frame has: a second request can reach the node before the application shows
    /// what the first did. [`Tester::semantics_action`] finds its element, waits for it and shows
    /// the frame after; this is for the actions and the refusals that verb has no word for.
    ///
    /// # Errors
    ///
    /// [`InvokeActionError`]: the request names no node, asks for an action FLUI has no counterpart
    /// of, or the node does not take it now.
    #[track_caller]
    pub fn accessibility_action(
        &mut self,
        request: ActionRequest,
    ) -> Result<ActionOutcome, InvokeActionError> {
        self.query("platform.accessibility_action", |host| {
            let presentation = host.primary_window().presentation_id();
            let pipeline = host
                .ui_runtime()
                .widgets()
                .pipeline_owner()
                .expect("BUG: a mounted window has a pipeline");
            host.enter(|ui_runtime| {
                invoke_semantics_action(ui_runtime, presentation, &pipeline, request)
            })
        })
    }
}
