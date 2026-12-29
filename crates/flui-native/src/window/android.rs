//! The Android window: [`AndroidWindow`] wraps `AndroidApp` to provide the
//! `PlatformWindow` trait, delegating to the native `ANativeWindow` for size
//! queries and raw-window-handle for GPU surface creation; beside it the
//! safe-area capture, the system-gesture exclusion and the system chrome
//! (the `Chrome` position, [`system_chrome::AndroidSystemChrome`]).
//!
//! The looper holds the window as its [`ActivityWindow`] and records the
//! Activity's lifecycle facts ([`ActivityFlags`]) the window reads.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

use android_activity::AndroidApp;
use android_activity::ndk::configuration::UiModeNight;
use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::{
    AdmittedCommand, ApplyError, Brightness, CapabilityAbsence, FrameRateHint, Unsupported,
    UnsupportedReason, WindowCapabilities, WindowGeometry, WindowOptions, WindowState,
};

use crate::display::scale::{RefusedScale, ScaleStreak};
use crate::host::{self, WindowFacets, WindowPositions};
use crate::input::regions::ProjectedInputRegions;
use crate::owner::android::captures::CaptureExclusion;
use crate::owner::android::java_view::CaptureCommand;
use crate::owner::android::java_view::{ActivityDragSource, JavaView, KeyboardReport};
use crate::owner::android::{
    ActivityFlags, ActivityPreferences, ActivityRef, ActivityWindow, ActivityWindowId, AndroidLoop,
};
use crate::owner::panic_boundary::contain_owner_callback;
use crate::window::activity::{activity_color_mode, unbuffered_input_sources};
use crate::window::capabilities::{ActivityFacts, activity_capabilities};
use crate::window::keyboard_motion::KeyboardMotion;
use crate::window::pointer_capture::{CaptureMirror, CaptureRequest, capture_request};
use crate::window::screen_on::ScreenOn;

use crate::text::WindowTextInput;
use crate::{
    input::availability::AndroidInputApis,
    owner::OpenWindowError,
    owner::window_delivery::WindowDelivery,
    version::gate::android::AndroidApi,
    version::gate::android::DragSource,
    version::gate::android::GestureExclusion,
    version::gate::android::PointerCapture,
    version::gate::android::TouchpadGestures,
    version::gate::android::WindowColorMode,
    window::state::{ReportedFacts, Sample, SampledGeometry, WindowStateCell},
};
use flui_platform::{Cursor, CursorError, PlatformWindow, WindowId, WindowInsets};

/// Android window wrapping the native ANativeWindow via `AndroidApp`
///
/// On Android there is only one window (the Activity surface). This struct
/// provides the `PlatformWindow` interface over that surface.
///
/// # Raw Window Handle
///
/// `AndroidApp` implements `HasWindowHandle` and `HasDisplayHandle`, so this
/// window can be used directly with wgpu for Vulkan surface creation.
#[derive(Clone)]
pub struct AndroidWindow {
    /// The window's identity, by which features keep what they hold of it.
    id: ActivityWindowId,
    app: AndroidApp,
    delivery: Rc<WindowDelivery>,
    redraw_requested: Arc<crate::owner::frame_demand::FrameDemand>,
    activity: Arc<ActivityFlags>,
    owner: std::thread::ThreadId,
    owner_signal: Weak<crate::owner::signal::OwnerSignal>,
    geometry_live: Arc<AtomicBool>,
    insets: Arc<CrossThreadMutex<insets::Capture>>,
    /// The exclusion rectangles last handed to the decor view, as projected.
    input_regions: Rc<RefCell<ProjectedInputRegions>>,
    /// What the table's positions made for the window: its actuator (the
    /// decor view and the vibrator, ADR-0210), its text input (the field the
    /// input method edits, and the capture of its text size), its bridge,
    /// and the system bars it styles.
    facets: WindowFacets,
    /// `FluiView`: the input method's editor, the drop target and the drag
    /// source (ADR-0348).
    java_view: Arc<JavaView>,
    /// The system drag source the drag transport made for the window.
    drag_source: Rc<dyn ActivityDragSource>,
    /// The preference source the loop keeps: the night mode, the density and
    /// the touch geometry the window reports, as it reads them.
    preferences: Arc<dyn ActivityPreferences>,
    /// The platform's API level, for the safe-area gates.
    api: AndroidApi,
    /// The last `PointerIcon.TYPE_*` posted to the decor view, for hover deduplication.
    last_cursor: Cell<Option<i32>>,
    /// The night mode last reported, which the snapshot's appearance reads.
    appearance: Rc<Cell<Brightness>>,
    displays: Arc<dyn crate::owner::android::HostDisplays>,
    /// The last refresh-rate request, applied again to every native window that
    /// replaces the one it was made on.
    frame_rate_hint: Rc<Cell<FrameRateHint>>,
    /// Whether the last density the loop read was refused, so a run of
    /// refusals is reported once.
    scale_streak: Rc<RefCell<ScaleStreak>>,
    /// The published window state (ADR-0237).
    snapshot: Arc<WindowStateCell>,
    /// Whether the system last said the window has the mouse
    /// (`onPointerCaptureChange`), which the snapshot publishes as the lock.
    pointer_capture: Rc<CaptureMirror>,
    /// What the Activity's windows asked of the flag that keeps them out of
    /// captures.
    captures: Arc<CaptureExclusion>,
    /// The screen it keeps on, by a flag of the Activity's, which outlasts a
    /// window: the one that replaces it starts without the flag.
    screen_on: Rc<ScreenOn<screen::LitActivity>>,
    /// Has the callback for system Back registered only while `handles_back`
    /// holds, and tells the window of its calls.
    system_navigation: Rc<back_invoked::AndroidSystemNavigation>,
}

impl std::fmt::Debug for AndroidWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidWindow")
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl AndroidWindow {
    /// The Activity's window `window` names, with what `positions` make of the
    /// table's window-level positions for it, delivering to `delivery`, whose
    /// frames count into the loop's count: a delivery that does not cannot be
    /// passed.
    fn new(
        window: &ActivityRef,
        positions: &WindowPositions<ActivityRef>,
        activity: Arc<ActivityFlags>,
        displays: Arc<dyn crate::owner::android::HostDisplays>,
        preferences: Arc<dyn ActivityPreferences>,
        drag_source: Rc<dyn ActivityDragSource>,
        delivery: crate::owner::android::CountedDelivery,
    ) -> Self {
        let delivery = Rc::new(delivery.into_inner());
        let ActivityRef {
            id,
            app,
            view: java_view,
            api,
            owner,
            signal: owner_signal,
            turn,
            captures,
        } = window.clone();
        // What a read queues for the window waits for a looper turn.
        if let Some(signal) = owner_signal.upgrade() {
            delivery.resume_through_signal(&signal, &turn);
        }
        let appearance = night_mode(&app, preferences.as_ref());
        let snapshot = Arc::new(WindowStateCell::open(sample_state(
            &app,
            preferences.as_ref(),
            displays.as_ref(),
            api,
            &activity,
            &Kept {
                appearance,
                insets: WindowInsets::ZERO,
                hovered: false,
                pointer_grab: flui_platform::CursorGrab::None,
                captures: captures.absence(),
            },
        )));
        let system_navigation =
            back_invoked::AndroidSystemNavigation::new(app.clone(), api, owner_signal.clone());
        Self {
            id,
            facets: positions.for_window(window),
            appearance: Rc::new(Cell::new(appearance)),
            app,
            delivery,
            redraw_requested: Arc::new(crate::owner::frame_demand::FrameDemand::new()),
            activity,
            owner,
            owner_signal,
            geometry_live: Arc::new(AtomicBool::new(true)),
            insets: Arc::new(CrossThreadMutex::new(insets::Capture::default())),
            input_regions: Rc::default(),
            java_view,
            drag_source,
            preferences,
            displays,
            frame_rate_hint: Rc::new(Cell::new(FrameRateHint::Default)),
            scale_streak: Rc::default(),
            snapshot,
            api,
            last_cursor: Cell::new(None),
            pointer_capture: Rc::default(),
            captures,
            screen_on: Rc::default(),
            system_navigation,
        }
    }

    /// The native window's size in device pixels; zero while there is none.
    fn device_size(&self) -> Size<i32> {
        let (width, height) = self.native_size();
        Size::new(width, height)
    }

    fn accept_insets(&self, sample: Option<insets::Sample>) {
        let size = self.device_size();
        let scale = self.scale();
        {
            let mut capture = self.insets.lock();
            let Some(sample) = sample else {
                return;
            };
            if !sample.is_for(size) {
                // Asked before a resize and answered after it. Asked again
                // once: a decor view that never reaches the window's size
                // must not keep the Java thread busy.
                if std::mem::take(&mut capture.retry_stale) {
                    drop(capture);
                    self.query_insets();
                }
                return;
            }
            capture.last = Some(sample);
            let Some(insets) = sample.logical(size, scale, capture.motion) else {
                return;
            };
            if !self.geometry_live.load(Ordering::Acquire) || insets == capture.accepted {
                return;
            }
            capture.accepted = insets;
        }
        ActivityWindow::publish_state(self);
        self.request_redraw();
    }

    fn query_insets(&self) {
        {
            let mut capture = self.insets.lock();
            if !matches!(capture.query, insets::Query::Idle)
                || !self.geometry_live.load(Ordering::Acquire)
            {
                return;
            }
            capture.query = insets::Query::Waiting;
        }
        let app = self.app.clone();
        let api = self.api;
        let capture = Arc::downgrade(&self.insets);
        let live = Arc::downgrade(&self.geometry_live);
        let signal = self.owner_signal.clone();
        let (unsampled, unsampled_live, unsampled_signal) =
            (capture.clone(), live.clone(), signal.clone());
        crate::owner::android::main_thread::post(
            &self.app,
            "the window's insets sample",
            move || {
                let sample = insets::sample(&app, api);
                if !live
                    .upgrade()
                    .is_some_and(|live| live.load(Ordering::Acquire))
                {
                    return Ok(());
                }
                if let Some(capture) = capture.upgrade() {
                    capture.lock().query = insets::Query::Ready(sample);
                }
                if let Some(signal) = signal.upgrade() {
                    let _ = signal.wake();
                }
                Ok(())
            },
            // A sample that never finished answers none, so the query does
            // not wait for ever; a window whose geometry is gone, as on
            // success, takes no answer.
            move |failure: crate::owner::android::main_thread::PostFailure| {
                tracing::warn!(?failure, "the window's insets were not sampled");
                if !unsampled_live
                    .upgrade()
                    .is_some_and(|live| live.load(Ordering::Acquire))
                {
                    return;
                }
                if let Some(capture) = unsampled.upgrade() {
                    capture.lock().query = insets::Query::Ready(None);
                }
                if let Some(signal) = unsampled_signal.upgrade() {
                    let _ = signal.wake();
                }
            },
        );
    }

    /// Get native window dimensions, returning (0, 0) if window is not
    /// available
    fn native_size(&self) -> (i32, i32) {
        native_extent(&self.app)
    }

    /// The window's published state for a caller that reads it
    /// (`PlatformWindow::state`), read again first when something invalidated
    /// it. A revision the read publishes is announced at the owner's turn,
    /// never from the read.
    fn current_state(&self) -> WindowState {
        self.snapshot.read(&self.delivery, || self.sample())
    }

    fn sample(&self) -> Sample {
        sample_state(
            &self.app,
            self.preferences.as_ref(),
            self.displays.as_ref(),
            self.api,
            &self.activity,
            &Kept {
                appearance: self.appearance.get(),
                insets: self.insets.lock().accepted,
                hovered: self.delivery.hovered(),
                pointer_grab: self.pointer_capture.grab(),
                captures: self.captures.absence(),
            },
        )
    }

    /// Read the activity surface again for its state publisher, announcing
    /// nothing.
    fn read_state(&self) -> crate::owner::window_delivery::Publication {
        self.snapshot.refresh(&self.delivery, || self.sample())
    }
}

impl ActivityWindow for AndroidWindow {
    fn activity_id(&self) -> ActivityWindowId {
        self.id
    }

    fn window_text(&self) -> &dyn std::any::Any {
        &*self.facets.text
    }

    /// The Activity reported a change: read its surface again, and raise
    /// `WindowHandler::state_changed` when that produced a new revision.
    fn publish_state(&self) {
        self.snapshot
            .publish_report(&self.delivery, || self.sample());
    }

    fn scale(&self) -> DevicePixelRatio {
        // The streak is let go of before the refusal is reported.
        let (scale, refused) = native_scale(
            &self.app,
            self.preferences.as_ref(),
            &mut self.scale_streak.borrow_mut(),
        );
        if let Some(refused) = refused {
            refused.report();
        }
        scale
    }

    /// The view's installation finished: what the window can do now.
    fn refresh_capabilities(&self) {
        self.delivery
            .set_input_capabilities(input_capabilities(self.api, self.java_view.is_ready()));
    }

    fn drag_ended(&self, result: bool) {
        self.drag_source.finish(result);
    }

    /// Ask the Java thread for the insets. A reply taken at a size the window
    /// no longer has is asked for once more; a request while a reply is out is
    /// asked again once that reply settles.
    fn request_insets(&self) {
        {
            let mut capture = self.insets.lock();
            capture.retry_stale = true;
            if !matches!(capture.query, insets::Query::Idle) {
                capture.requery = true;
                return;
            }
        }
        self.query_insets();
    }

    fn settle_insets(&self) {
        let (sample, requery) = {
            let mut capture = self.insets.lock();
            let insets::Query::Ready(sample) = capture.query else {
                return;
            };
            capture.query = insets::Query::Idle;
            (sample, std::mem::take(&mut capture.requery))
        };
        self.accept_insets(sample);
        if requery {
            // Asked directly, without arming the stale retry again, so this
            // asks once more and no more.
            self.query_insets();
        }
    }

    fn settle_captures(&self, now: web_time::Instant) {
        if self.captures.overdue(now) {
            tracing::warn!(
                target: "flui_native::android",
                "Android's main thread did not keep the window out of captures in time: it is \
                 drawn, and captures see it"
            );
        }
        if self.captures.take_change() {
            ActivityWindow::publish_state(self);
        }
    }

    /// The keyboard moves: the sample already taken at the motion's end
    /// moves along it now, and one taken later does as it arrives. A report
    /// with no length of time (a motion the user drives) leaves the keyboard
    /// at rest, jumping to where it ends up.
    fn keyboard_motion(&self, report: KeyboardReport) {
        let motion = KeyboardMotion::try_from_report(
            report.from,
            report.to,
            report.start,
            report.duration_millis,
            report.values,
        );
        let last = {
            let mut capture = self.insets.lock();
            capture.motion = motion;
            capture.last
        };
        self.accept_insets(last);
    }

    /// The motion ended: the keyboard is at rest where the next sample puts it.
    fn keyboard_settled(&self) {
        let last = {
            let mut capture = self.insets.lock();
            capture.motion = None;
            capture.last
        };
        self.accept_insets(last);
        self.request_insets();
    }

    /// The system's answer is the snapshot's: the lock is published when the
    /// window has the mouse and gone when it lost it, whatever was asked.
    fn pointer_capture_changed(&self, held: bool) {
        if self.pointer_capture.report(held) {
            ActivityWindow::publish_state(self);
        }
    }

    /// Report a night-mode change from the configuration that just changed,
    /// as the preference source reads it. A failed read keeps the night mode
    /// last reported.
    fn settle_appearance(&self) {
        let appearance = match self.preferences.night_mode() {
            Ok(night) => appearance_of(night),
            Err(error) => {
                tracing::warn!(%error, "Android night-mode query failed");
                return;
            }
        };
        if self.appearance.replace(appearance) != appearance {
            ActivityWindow::publish_state(self);
        }
    }

    fn invalidate_text_sizing(&self) {
        self.facets.text.invalidate_sizing();
    }

    fn fence_text_sizing(&self) {
        self.facets.text.fence_sizing();
    }

    /// Replacing the Activity presentation retires this projection capability,
    /// even if an old handle still keeps the shared AndroidApp alive.
    fn revoke_geometry(&self) {
        self.geometry_live.store(false, Ordering::Release);
        self.facets.text.invalidate_sizing();
    }

    /// The window is going away: its field and its drag are detached, and it
    /// lets go of the mouse through the capture owner. The owner's answers
    /// reach the loop's window only, which this one is no longer, so the
    /// window's own copy is let go and published here.
    fn retire_java_view(&self) {
        // The field commits what it composes, which its listeners hear: a
        // panic of theirs leaves the rest of the window to be taken down.
        contain_owner_callback(|| self.facets.text.detach());
        self.screen_on.let_go();
        self.facets.accessibility.detach();
        self.system_navigation.end(&self.delivery);
        self.system_navigation.retire();
        self.drag_source.retire();
        if self.api.since::<PointerCapture>().is_some() {
            self.java_view
                .capture_command(CaptureCommand::Release(self.id));
            if self.pointer_capture.report(false) {
                ActivityWindow::publish_state(self);
            }
        }
    }

    /// Send the system the refresh-rate request this window last made, to the
    /// native window it has now. A request rides on one `ANativeWindow`, so a
    /// replacement starts without it.
    fn apply_frame_rate_hint(&self) {
        let hint = self.frame_rate_hint.get();
        if let Some(native) = self.app.native_window() {
            self.displays.request_frame_rate(&native, hint);
        }
    }

    /// Read whether a redraw is pending without consuming it. The event loop
    /// uses this only to choose its poll timeout; native lifecycle events may
    /// still suspend execution before delivery becomes possible.
    fn has_redraw_request(&self) -> bool {
        self.redraw_requested.pending() && self.captures.lets_frames_through()
    }

    /// Consume a redraw only when the same loop turn can deliver its frame.
    fn take_deliverable_redraw_request(&self) -> bool {
        take_deliverable_redraw_request(
            &self.redraw_requested,
            self.activity.standing().gate().frames && self.captures.lets_frames_through(),
        )
    }

    fn set_activity_attached(&self, attached: bool) {
        if !attached {
            let scale = self.scale().get();
            self.system_navigation.cut_off(&self.delivery, scale);
        }
        self.system_navigation.set_activity_attached(attached);
    }

    fn deliver_system_back(&self) {
        let scale = self.scale().get();
        self.system_navigation
            .deliver_pending(&self.delivery, scale);
    }
}

/// What the window's input can do at `api`, with `FluiView` installed or not.
fn input_capabilities(
    api: AndroidApi,
    java_view: bool,
) -> flui_platform::input::capabilities::InputCapabilities {
    crate::input::availability::android(AndroidInputApis {
        gesture_exclusion: api.since::<GestureExclusion>().is_some(),
        touchpad_gestures: api.since::<TouchpadGestures>().is_some(),
        drag_source: java_view && api.since::<DragSource>().is_some(),
    })
}

/// The native window's size in pixels, `(0, 0)` while there is none.
fn native_extent(app: &AndroidApp) -> (i32, i32) {
    if let Some(native_window) = app.native_window() {
        (native_window.width(), native_window.height())
    } else {
        (0, 0)
    }
}

/// Device pixels per logical pixel: the density the preference source reads
/// from the Activity's display metrics, else the native configuration's.
fn native_scale(
    app: &AndroidApp,
    preferences: &dyn ActivityPreferences,
    streak: &mut ScaleStreak,
) -> (DevicePixelRatio, Option<RefusedScale>) {
    if let Ok(ratio) = preferences.pixel_ratio() {
        return (ratio, None);
    }
    // android-activity config returns density as DPI / 160
    // Default to 2.0 if config is unavailable; a density that is none is
    // the hosts' one rule's to read.
    let config = app.config();
    let density = config.density().unwrap_or(320);
    streak.read(f64::from(density) / 160.0, "Android configuration density")
}

/// What the window kept of facts the Activity reported earlier: the night
/// mode its configuration last said, the insets last accepted, the hover
/// last reported and the grab the system's last word on its pointer capture
/// is ([`CaptureMirror::grab`]).
struct Kept {
    appearance: Brightness,
    insets: WindowInsets,
    hovered: bool,
    pointer_grab: flui_platform::CursorGrab,
    /// Why captures see the window however it asks.
    captures: Option<CapabilityAbsence>,
}

/// The activity surface as the system reports it now, with what the window
/// `kept`. The activity fills its display with no frame, title or position of
/// its own. A native window that reports a size no window has (a negative
/// one, while its surface is going) costs the sample its geometry and
/// nothing else: the focus, visibility and lifecycle are still published.
fn sample_state(
    app: &AndroidApp,
    preferences: &dyn ActivityPreferences,
    displays: &dyn crate::owner::android::HostDisplays,
    api: AndroidApi,
    activity: &ActivityFlags,
    kept: &Kept,
) -> Sample {
    let (width, height) = native_extent(app);
    // The loop reports a refused density from its own reading
    // (`ActivityWindow::scale`); a sample runs where nothing may be reported.
    let (scale, _reported_by_the_loop) =
        native_scale(app, preferences, &mut ScaleStreak::default());
    let size = Size::new(
        scale.to_logical(f64::from(width)),
        scale.to_logical(f64::from(height)),
    );
    let standing = activity.standing();
    let geometry = flui_platform::WindowExtent::try_new(size).map(|extent| SampledGeometry {
        outer: WindowGeometry::unplaced(extent),
        content: extent,
        normal: None,
    });
    Sample::read(geometry, |state| {
        let state = state
            // An Activity cannot hide its window; between `onStop` and `onStart`
            // the system keeps it from the screen, which is its occlusion.
            .with_visible(true)
            .with_resizable(false)
            .with_frame(flui_platform::WindowFrame::None)
            .with_display(displays.activity_display());
        ReportedFacts {
            // No native window (terminated, or not yet made) is no drawable area.
            metrics: flui_foundation::geometry::WindowMetrics::try_new(
                Size::new(width, height),
                scale,
            )
            .ok(),
            brightness: kept.appearance,
            insets: kept.insets,
            // Running while on screen, paused or not, and focused while in
            // the foreground with the input focus (ADR-0366).
            execution: standing.gate().execution,
            occluded: !standing.visible,
            hovered: kept.hovered,
            focus: standing.focus(),
            capabilities: activity_capabilities(activity_facts(api, displays, kept.captures)),
            // The user can resize a freeform or split-screen window, which
            // this host does not read: it cannot tell.
            interaction: flui_platform::WindowInteraction::Unknown,
            // Pointer capture is the lock, as the system last answered it;
            // the snapshot keeps it only for a focused window.
            cursor_grab: kept.pointer_grab,
            // The system stacks the window.
            level: flui_platform::WindowLevel::Normal,
            // No material: the system draws nothing behind the content.
            backdrop: false,
        }
        .onto(state)
    })
}

/// What the system said at `api`, at the displays' last sample and of the
/// Activity's `captures` that its window's capabilities rest on.
fn activity_facts(
    api: AndroidApi,
    displays: &dyn crate::owner::android::HostDisplays,
    captures: Option<CapabilityAbsence>,
) -> ActivityFacts {
    ActivityFacts {
        api,
        captures,
        frame_rate_hint: displays.frame_rate_hint(),
        cross_window_blur: displays.cross_window_blur(),
    }
}

fn take_deliverable_redraw_request(
    redraw_requested: &crate::owner::frame_demand::FrameDemand,
    execution_running: bool,
) -> bool {
    execution_running && redraw_requested.take()
}

impl crate::host_window::CoreHostWindow for AndroidWindow {
    fn window_delivery(&self) -> &WindowDelivery {
        &self.delivery
    }
}

impl crate::host_window::HostWindow for AndroidWindow {
    /// A stopped Activity's surface is released, and Android tells no covering.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface {
        flui_platform::OccludedSurface::Discarded
    }

    fn accessibility(&self) -> Option<Rc<dyn flui_semantics::platform::PlatformAccessibility>> {
        Some(Rc::clone(&self.facets.accessibility) as _)
    }

    fn capture_text_sizing(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        if self.owner != std::thread::current().id() {
            return Err(crate::TextSizingCaptureError::WrongThread);
        }
        if !self.geometry_live.load(Ordering::Acquire)
            || self.app.native_window().is_none()
            || !self
                .owner_signal
                .upgrade()
                .is_some_and(|signal| signal.accepting())
        {
            return Err(crate::TextSizingCaptureError::Unavailable);
        }
        self.facets.text.capture_sizing()
    }

    /// The window's input method host (ADR-0090, ADR-0348): `FluiView`'s
    /// `InputConnection` serves the focused field's store.
    fn text_store_host(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Option<Rc<dyn flui_platform::text::store::TextStoreHost>> {
        self.facets
            .text
            .window_text_input()
            .and_then(WindowTextInput::store_host)
    }
}

impl host::Window<AndroidLoop> for AndroidWindow {
    /// The Activity's one window is the loop's to track (its window slot);
    /// what each window shares is what it hands out of the window-level
    /// positions.
    type Shared = WindowPositions<ActivityRef>;
    /// A window by the Activity it shows and its identity.
    type Ref = ActivityRef;

    fn open(
        owner: &AndroidLoop,
        positions: &Rc<WindowPositions<ActivityRef>>,
        options: WindowOptions,
        handler: Rc<dyn flui_platform::WindowHandler>,
    ) -> Result<Rc<dyn crate::host_window::HostWindow>, OpenWindowError> {
        // Refused for what a command is refused for, though an activity
        // takes neither its size nor limits from the options.
        options.geometry()?;
        match unbuffered_input_sources(options.input_latency, owner.api) {
            Some(sources) => {
                let app = owner.app.clone();
                // The view hierarchy belongs to the Java main thread.
                crate::owner::android::main_thread::run(
                    &owner.app,
                    "unbuffered input dispatch",
                    move || {
                        if let Err(error) = unbuffered_input::apply(&app, sources) {
                            tracing::warn!(
                                target: "flui_native::android",
                                %error,
                                "the window's input dispatch was not changed"
                            );
                        }
                    },
                );
            }
            None if options.input_latency == flui_platform::InputLatency::Low => {
                tracing::debug!(
                    target: "flui_native::android",
                    "below API 30 the system batches input once per frame"
                );
            }
            None => {}
        }
        let id = owner.window_ids.next()?;
        if let Some(mode) = options
            .os_options
            .android
            .as_ref()
            .and_then(|android| activity_color_mode(android.color_mode))
        {
            if owner.api.since::<WindowColorMode>().is_some() {
                let app = owner.app.clone();
                // The window's attributes belong to the Java main thread.
                crate::owner::android::main_thread::run(
                    &owner.app,
                    "the window's colour mode",
                    move || {
                        if let Err(error) = color_mode::apply(&app, mode) {
                            tracing::warn!(
                                target: "flui_native::android",
                                %error,
                                "the window's colour mode was not set"
                            );
                        }
                    },
                );
            } else {
                tracing::debug!(
                    target: "flui_native::android",
                    "below API 26 the window keeps the display's default colour mode"
                );
            }
        }
        let cancelled = owner.input.capture_lost();
        let reference = ActivityRef {
            id,
            app: owner.app.clone(),
            view: Arc::clone(&owner.java_view),
            api: owner.api,
            owner: std::thread::current().id(),
            signal: Arc::downgrade(&owner.owner_signal),
            turn: Rc::clone(&owner.turn),
            captures: Arc::clone(&owner.captures),
        };
        // Before the window can be asked for its first frame, which then waits
        // for the flag; and a window that asks for nothing takes back what the
        // one before it asked.
        capture::exclude(
            &reference.app,
            &reference.captures,
            &reference.signal,
            options.excluded_from_capture,
        );
        let drag_source = owner
            .java_view
            .transfer()
            .drag_source(Arc::clone(&owner.java_view), owner.api);
        let window = Rc::new(AndroidWindow::new(
            &reference,
            positions,
            Arc::clone(&owner.activity),
            Arc::clone(&owner.displays),
            Arc::clone(&owner.preferences),
            drag_source,
            // Each frame the handler runs counts into the loop's count, which
            // arms a delivered wake deadline again only after a frame ran.
            crate::owner::android::window_delivery(
                handler,
                input_capabilities(owner.api, owner.java_view.is_ready()),
                owner.frames.clone(),
            ),
        ));
        window
            .delivery
            .publish_through_owner(&window, AndroidWindow::read_state);
        // The devices outlast the window: one opened later starts with those
        // the Activity heard from before.
        window.delivery.read_devices_through(
            Rc::downgrade(&owner.input),
            <dyn crate::owner::android::ActivityInput>::devices_present,
        );
        let previous = owner
            .window
            .borrow_mut()
            .replace(Rc::clone(&window) as Rc<dyn ActivityWindow>);
        if let Some(previous) = previous {
            previous.retire_java_view();
            previous.revoke_geometry();
            for event in cancelled {
                previous.delivery().dispatch_input(event);
            }
        }
        tracing::info!("Android window created (wrapping ANativeWindow)");
        Ok(window)
    }

    fn capabilities(owner: &AndroidLoop, _: &WindowPositions<ActivityRef>) -> WindowCapabilities {
        activity_capabilities(activity_facts(
            owner.api,
            owner.displays.as_ref(),
            owner.captures.absence(),
        ))
    }

    fn frame_inset(
        _: &AndroidLoop,
        _: &WindowPositions<ActivityRef>,
        _: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        // The Activity fills its display with no frame, title or border.
        Size::new(0.0, 0.0)
    }

    /// Android's display handle, which carries no pointer.
    fn display_connection(
        _: &AndroidLoop,
        _: &WindowPositions<ActivityRef>,
    ) -> std::sync::Arc<dyn flui_platform::DisplayConnection> {
        std::sync::Arc::new(crate::display_connection::PointerlessDisplay::Android)
    }
}

/// The light/dark half of the activity's configuration: night mode is the
/// system dark theme (or the app's `AppCompatDelegate` override of it), as the
/// preference source reads it. The native configuration stands in when the
/// Java read fails; it is current only until the first change the Activity
/// handles in place.
fn night_mode(app: &AndroidApp, preferences: &dyn ActivityPreferences) -> Brightness {
    appearance_of(
        preferences
            .night_mode()
            .unwrap_or_else(|_| app.config().ui_mode_night() == UiModeNight::Yes),
    )
}

fn appearance_of(night: bool) -> Brightness {
    if night {
        Brightness::Dark
    } else {
        Brightness::Light
    }
}

impl PlatformWindow for AndroidWindow {
    /// The id the loop issued as the window opened: a later window of the
    /// Activity, after its native window went and came back, has another.
    fn id(&self) -> WindowId {
        self.id.window()
    }

    /// Kept and sent with every native window the Activity gets, from API 30.
    fn set_frame_rate_hint(&self, hint: FrameRateHint) -> Result<(), Unsupported> {
        if !self.displays.frame_rate_hint().is_available() {
            return Err(Unsupported::new(UnsupportedReason::NotOnThisDevice));
        }
        self.frame_rate_hint.set(hint);
        self.apply_frame_rate_hint();
        Ok(())
    }

    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        if self.owner != std::thread::current().id() {
            return Err(flui_platform::PreferenceQueryError::WrongThread);
        }
        if !self.geometry_live.load(Ordering::Acquire)
            || self.app.native_window().is_none()
            || !self
                .owner_signal
                .upgrade()
                .is_some_and(|signal| signal.accepting())
        {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::Unavailable,
            )
            .into());
        }
        self.preferences.gesture_geometry().map(Some)
    }

    /// An Activity's window shares no desktop with other windows of the
    /// process.
    fn window_at(&self, _: flui_foundation::geometry::Point<f64>) -> flui_platform::WindowAt {
        flui_platform::WindowAt::Unknown
    }

    /// The Activity shows its window when it opens; there is no reveal to
    /// defer.
    fn reveal_after_first_frame(&self) {}

    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        Some(Rc::clone(&self.facets.chrome))
    }

    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        Some(Rc::clone(&self.system_navigation) as Rc<dyn flui_platform::PlatformSystemNavigation>)
    }

    fn text_input(&self) -> Option<Rc<dyn flui_platform::PlatformTextInput>> {
        self.facets
            .text
            .window_text_input()
            .and_then(WindowTextInput::ime)
    }

    /// The first request since the last frame wakes the looper, which
    /// otherwise blocks until something else does.
    fn request_redraw(&self) {
        flui_platform::RedrawRequester::request_redraw(&self.redraw());
    }

    /// Never asked: Android tells no covering and keeps no covered window's
    /// surface (`occluded_surface`), so no frame is owed to one (ADR-0389).
    fn request_frame_at(&self, _: Option<flui_platform::EventTime>) {}

    fn redraw_requester(&self) -> Arc<dyn flui_platform::RedrawRequester> {
        Arc::new(self.redraw())
    }

    fn surface_target(&self) -> Arc<dyn flui_platform::SurfaceTarget> {
        Arc::new(AndroidSurface {
            app: self.app.clone(),
            looper: self.owner,
            kept: CrossThreadMutex::new(None),
            retirement: self.delivery.retirement(),
        })
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        // The system owns the surface and the Activity's lifetime: admission
        // refuses every command but what captures see, a pointer lock from
        // API 26 and what the window always is: the normal mode and level. An
        // Activity cannot
        // bring its task to the front itself: the user and the system decide
        // which task is shown.
        match command.against(&self.snapshot.published_capabilities())? {
            // Only a focused window asks: the system gives the mouse to such
            // a window alone, and the window holds a grab only while it has
            // the focus. The system answers later (`onPointerCaptureChange`),
            // which publishes; until then the snapshot says what is held.
            flui_platform::WindowCommand::SetCursorGrab(flui_platform::CursorGrab::Locked) => {
                let asked = match capture_request(
                    self.activity.standing().focus().is_focused(),
                    self.java_view.is_ready(),
                ) {
                    CaptureRequest::Ask => {
                        self.java_view
                            .capture_command(CaptureCommand::Request(self.id));
                        Ok(())
                    }
                    CaptureRequest::Nothing => Ok(()),
                    CaptureRequest::Refuse => Err(ApplyError::failed(
                        "FluiView is not in the window: nothing can take the mouse".to_owned(),
                    )),
                };
                ActivityWindow::publish_state(self);
                asked
            }
            // The release is the capture owner's to carry out and the
            // system's to answer; the snapshot is published on this exit
            // too, and again when the owner reports the change.
            flui_platform::WindowCommand::SetCursorGrab(flui_platform::CursorGrab::None) => {
                if self.api.since::<PointerCapture>().is_some() {
                    self.java_view
                        .capture_command(CaptureCommand::Release(self.id));
                }
                ActivityWindow::publish_state(self);
                Ok(())
            }
            flui_platform::WindowCommand::ExcludeFromCapture(excluded) => {
                capture::exclude(&self.app, &self.captures, &self.owner_signal, excluded);
                Ok(())
            }
            // The Activity's flag is the window's that has replaced this one.
            flui_platform::WindowCommand::KeepScreenOn(true)
                if !self.geometry_live.load(Ordering::Acquire) =>
            {
                Err(ApplyError::Closed)
            }
            flui_platform::WindowCommand::KeepScreenOn(on) => self
                .screen_on
                .keep(on, || Ok(screen::LitActivity::keep(&self.app))),
            flui_platform::WindowCommand::SetMode(flui_platform::WindowMode::Normal)
            | flui_platform::WindowCommand::SetLevel(flui_platform::WindowLevel::Normal)
            | flui_platform::WindowCommand::RequestAttention(None) => Ok(()),
            other => Err(crate::window::state::not_carried_out(&other)),
        }
    }

    fn state(&self) -> WindowState {
        self.current_state()
    }

    /// Apply a system `PointerIcon` (or `TYPE_NULL` for `Cursor::Hidden`) to
    /// the Activity's decor view on the Java main thread from API 24.
    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        if self.delivery.retirement().is_retired() {
            return Err(Unsupported::new(UnsupportedReason::NoWindow).into());
        }
        let icon_type = crate::window::mobile_cursor::android::decide(self.api, cursor)?;
        if self.last_cursor.replace(Some(icon_type)) == Some(icon_type) {
            return Ok(());
        }
        let app = self.app.clone();
        crate::owner::android::main_thread::run(&self.app, "pointer icon", move || {
            if let Err(error) = crate::window::mobile_cursor::android::apply(&app, icon_type) {
                tracing::warn!(
                    target: "flui_native::android",
                    %error,
                    "pointer icon was not applied"
                );
            }
        });
        Ok(())
    }

    fn haptics(&self) -> Option<Rc<dyn flui_platform::haptics::PlatformHaptics>> {
        Some(Rc::clone(&self.facets.haptics))
    }

    /// `FluiView.startDragAndDrop`, once the view is installed, from API 24:
    /// what `InputCapabilities::outgoing_drag` claims.
    fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
        (self.java_view.is_ready() && self.api.since::<DragSource>().is_some()).then(|| {
            Rc::clone(&self.drag_source)
                as Rc<dyn flui_platform::transfer::drag::PlatformDragSource>
        })
    }

    /// Projects the regions to the surface's pixels and, when the projection changed,
    /// hands the exclusion rectangles to the decor view on the Java main thread. The
    /// native surface fills the decor view, so both share one pixel space. Before API 29
    /// the OS has no such call and the capability reports `Unavailable`.
    fn set_input_regions(&self, regions: &[InputRegion]) -> Result<(), Unsupported> {
        // A retired window's decor view is its successor's now: it posts
        // nothing there.
        if self.delivery.retirement().is_retired() {
            return Err(Unsupported::new(UnsupportedReason::NoWindow));
        }
        if self.api.since::<GestureExclusion>().is_none() {
            return Err(Unsupported::new(UnsupportedReason::NotOnThisDevice));
        }
        let scale = self.scale();
        if !ProjectedInputRegions::update_in(&self.input_regions, |p| p, regions, scale, None) {
            return Ok(());
        }
        let rects: Vec<[i32; 4]> = self
            .input_regions
            .borrow()
            .sent()
            .iter()
            .filter(|region| region.kind() == InputRegionKind::SystemGestureExclusion)
            .map(|region| {
                let rect = region.rect();
                [rect.left(), rect.top(), rect.right(), rect.bottom()]
            })
            .collect();
        let app = self.app.clone();
        // Posted in call order to the main looper, so the last projection is the one the
        // view keeps.
        crate::owner::android::main_thread::run(&self.app, "system gesture exclusion", move || {
            if let Err(error) = gesture_exclusion::apply(&app, &rects) {
                tracing::warn!(
                    target: "flui_native::android",
                    %error,
                    "system gesture exclusion rectangles were not applied"
                );
            }
        });
        Ok(())
    }
}

impl AndroidWindow {
    /// How any thread asks this window for a frame.
    fn redraw(&self) -> AndroidRedraw {
        AndroidRedraw {
            app: self.app.clone(),
            requested: Arc::clone(&self.redraw_requested),
            retirement: self.delivery.retirement(),
        }
    }
}

/// An Android window's redraw requester: the first request since the last
/// frame wakes the looper, from any thread.
struct AndroidRedraw {
    app: AndroidApp,
    requested: Arc<crate::owner::frame_demand::FrameDemand>,
    retirement: crate::owner::window_delivery::Retirement,
}

impl flui_platform::RedrawRequester for AndroidRedraw {
    fn request_redraw(&self) {
        if !self.retirement.is_retired() && self.requested.request() {
            self.app.create_waker().wake();
        }
    }
}

/// An Android window's surface target (ADR-0254 §5): the Activity's
/// `ANativeWindow`, on the looper thread.
///
/// It answers `Unavailable` off the looper thread, while the Activity has no
/// native window (from `TerminateWindow` to the next `InitWindow`), and once
/// the window was retired (the looper's exit). An ordinary pause keeps the
/// native window, and the target with it: the surface is released by the
/// handler's `surface_changed(Release)`, not by this answer.
struct AndroidSurface {
    app: AndroidApp,
    /// The looper thread, the one that creates and replaces the surface.
    looper: std::thread::ThreadId,
    /// A counted reference to the native window the target last handed out,
    /// so the pointer in that handle stays valid, whatever the glue does
    /// with its own reference, until the target drops or hands out the
    /// window that replaced it. Only the looper thread locks it (`native_window`
    /// answers no other), and a lock because `SurfaceTarget` is `Send + Sync`.
    kept: CrossThreadMutex<Option<android_activity::ndk::native_window::NativeWindow>>,
    retirement: crate::owner::window_delivery::Retirement,
}

impl AndroidSurface {
    /// The Activity's native window, where this target answers at all: on the
    /// looper thread, before the window's retirement, while the Activity has
    /// one. Both of the target's handles answer `Unavailable` otherwise.
    fn native_window(
        &self,
    ) -> Result<android_activity::ndk::native_window::NativeWindow, raw_window_handle::HandleError>
    {
        if std::thread::current().id() != self.looper || self.retirement.is_retired() {
            return Err(raw_window_handle::HandleError::Unavailable);
        }
        // `native_window()` answers `None` exactly while no ANativeWindow is
        // live: from `MainEvent::TerminateWindow` (cleared in `post_exec_cmd`
        // once that callback returned) to the next `MainEvent::InitWindow`
        // (set in `pre_exec_cmd` before it). A pause does not clear it.
        self.app
            .native_window()
            .ok_or(raw_window_handle::HandleError::Unavailable)
    }
}

impl raw_window_handle::HasWindowHandle for AndroidSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let current = self.native_window()?;
        let ptr = {
            let mut kept = self.kept.lock();
            // The kept reference holds its window alive, so an equal address
            // is that same window, never a new one at a reused address.
            if kept.as_ref().is_none_or(|kept| kept.ptr() != current.ptr()) {
                let replaced = kept.replace(current);
                if self.retirement.is_kept() {
                    // A raster thread that did not answer may still present
                    // over the window it replaces (ADR-0305 §9).
                    #[expect(
                        clippy::mem_forget,
                        reason = "ADR-0305 §9: a kept window's earlier native window stays acquired"
                    )]
                    std::mem::forget(replaced);
                }
            }
            kept.as_ref()
                .expect("BUG: a native window was just kept")
                .ptr()
                .cast()
        };
        let raw = raw_window_handle::RawWindowHandle::AndroidNdk(
            raw_window_handle::AndroidNdkWindowHandle::new(ptr),
        );
        #[expect(
            unsafe_code,
            reason = "`borrow_raw` of a window handle that is not in use once its window is released, as the SAFETY comment below states"
        )]
        // SAFETY: `ptr` is the ANativeWindow `kept` holds a counted reference
        // to (`ANativeWindow_acquire`), so it is valid until the target drops
        // or a later call here keeps another window in its place. This
        // method answers on the looper thread alone, and there the Activity
        // has another window only after `TerminateWindow`, where the window's
        // handler released the surface made from this handle
        // (`surface_changed(Release)`, delivered before the glue lets the
        // window go). A handle is borrowed to make that surface and is not
        // kept past it, so none is in use when its window is released.
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

impl raw_window_handle::HasDisplayHandle for AndroidSurface {
    /// Answers where [`window_handle`](raw_window_handle::HasWindowHandle::window_handle)
    /// does: a display handle for a window that has no surface to make would
    /// say the target is usable when it is not.
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.native_window()?;
        let raw = raw_window_handle::RawDisplayHandle::Android(
            raw_window_handle::AndroidDisplayHandle::new(),
        );
        #[expect(
            unsafe_code,
            reason = "`borrow_raw` of an Android display handle, which carries no fields, as the SAFETY comment below states"
        )]
        // SAFETY: an Android display handle carries no fields: there is
        // nothing for `borrow_raw` to keep valid.
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(raw) })
    }
}

impl flui_platform::SurfaceTarget for AndroidSurface {
    /// Android has no frame callback to arm before a present: it returns at
    /// once.
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    /// Records the keep, which may come while the window is open; nothing
    /// visible changes. The Activity's window is the system's to destroy, and
    /// the surface a raster thread may still present over was made from a
    /// handle this target handed out, whose `ANativeWindow` it holds a
    /// counted reference to (`kept`). The target, leaked, never releases it;
    /// once kept, a native window it replaces stays acquired too, and once
    /// retired it hands out no other, so each stays valid for the life of the
    /// process, whatever the glue does with its own reference.
    fn keep_past_close(&self) {
        let _first = self.retirement.keep_past_close();
    }
}

#[path = "android/back_invoked.rs"]
mod back_invoked;

mod insets {
    //! Capture the system bars, cutout, keyboard and system gesture regions on
    //! the Java view thread.

    use android_activity::AndroidApp;
    use flui_foundation::geometry::Size;
    use flui_platform::WindowInsets;
    use jni::Env;
    use jni::objects::JObject;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::graphics::InsetsApi29;
    use crate::android_sdk::android::view::{
        View, Window, WindowInsetsApi28, WindowInsetsApi29, WindowInsetsApi30,
        WindowInsetsTypeApi30,
    };

    use crate::version::gate::android::{
        AndroidApi, DisplayCutout, InsetsByType, SystemGestureInsets,
    };
    use crate::window::activity_insets::Edges;
    pub(super) use crate::window::activity_insets::Sample;
    use crate::window::keyboard_motion::KeyboardMotion;

    #[derive(Clone, Copy)]
    pub(super) enum Query {
        Idle,
        Waiting,
        Ready(Option<Sample>),
    }

    pub(super) struct Capture {
        pub(super) accepted: WindowInsets,
        pub(super) query: Query,
        /// A reply taken at a size the window no longer has is asked for again.
        pub(super) retry_stale: bool,
        /// A change was reported while a reply was out: once it settles, ask
        /// again, since that reply may predate the change.
        pub(super) requery: bool,
        /// The sample `accepted` was made from, read again when a motion
        /// arrives or ends.
        pub(super) last: Option<Sample>,
        /// The keyboard's motion `FluiKeyboardMotion` last reported, until it
        /// reports the motion's end.
        pub(super) motion: Option<KeyboardMotion>,
    }

    impl Default for Capture {
        fn default() -> Self {
            Self {
                accepted: WindowInsets::ZERO,
                query: Query::Idle,
                retry_stale: false,
                requery: false,
                last: None,
                motion: None,
            }
        }
    }

    /// Must run on Android's Java main thread. The safe area is the system bars
    /// and the display cutout: from API 30 the bars as they are now, so a hidden
    /// bar (immersive or fullscreen content) reserves no space; below it the
    /// stable reading, which keeps a hidden bar's space. The keyboard is the
    /// input method's insets (`Type.ime()`) from API 30; below it, the whole
    /// system window bottom once it exceeds the stable one (the input method is
    /// up under `adjustResize`), measured from the window's edge as `Type.ime()`
    /// is, the way AndroidX's `WindowInsetsCompat` reads it. The system gesture
    /// regions are read from API 29.
    pub(super) fn sample(app: &AndroidApp, api: AndroidApi) -> Option<Sample> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
            let view = env.as_cast::<View<'_>>(&decor)?;
            let insets = view.get_root_window_insets(env)?;
            if insets.is_null() {
                return Ok(None);
            }
            let width = view.get_width(env)?;
            let height = view.get_height(env)?;
            let mut safe_area: [i32; 4];
            let mut keyboard = [0; 4];
            if api.since::<InsetsByType>().is_some() {
                let bars = WindowInsetsTypeApi30::system_bars(env)?;
                let cutout = WindowInsetsTypeApi30::display_cutout(env)?;
                safe_area = insets_of_type(env, &insets, bars | cutout)?;
                let ime = WindowInsetsTypeApi30::ime(env)?;
                keyboard = insets_of_type(env, &insets, ime)?;
            } else {
                let stable =
                    env.as_cast::<crate::android_sdk::android::view::WindowInsets<'_>>(&insets)?;
                safe_area = [
                    stable.get_stable_inset_top(env)?,
                    stable.get_stable_inset_right(env)?,
                    stable.get_stable_inset_bottom(env)?,
                    stable.get_stable_inset_left(env)?,
                ];
                let system_bottom = stable.get_system_window_inset_bottom(env)?;
                if system_bottom > safe_area[2] {
                    keyboard[2] = system_bottom;
                }
            }
            if api.since::<DisplayCutout>().is_some() && api.since::<InsetsByType>().is_none() {
                let cutout = env
                    .as_cast::<WindowInsetsApi28<'_>>(&insets)?
                    .get_display_cutout(env)?;
                if !cutout.is_null() {
                    let safe_insets = [
                        cutout.get_safe_inset_top(env)?,
                        cutout.get_safe_inset_right(env)?,
                        cutout.get_safe_inset_bottom(env)?,
                        cutout.get_safe_inset_left(env)?,
                    ];
                    for (edge, inset) in safe_area.iter_mut().zip(safe_insets) {
                        *edge = (*edge).max(inset);
                    }
                }
            }
            let system_gestures = if api.since::<SystemGestureInsets>().is_some() {
                let gestures = env
                    .as_cast::<WindowInsetsApi29<'_>>(&insets)?
                    .get_system_gesture_insets(env)?;
                edges_of(env, &gestures)?
            } else {
                [0; 4]
            };
            Ok(Some(Sample {
                size: Size::new(width, height),
                safe_area,
                keyboard,
                system_gestures,
            }))
        })
        .ok()
        .flatten()
    }

    /// The edges `insets` gives the types in `mask` (API 30).
    fn insets_of_type(
        env: &mut Env<'_>,
        insets: &JObject<'_>,
        mask: i32,
    ) -> jni::errors::Result<Edges> {
        let edges = env
            .as_cast::<WindowInsetsApi30<'_>>(insets)?
            .get_insets(env, mask)?;
        edges_of(env, &edges)
    }

    /// The fields of an `android.graphics.Insets`, as top, right, bottom, left.
    fn edges_of(env: &mut Env<'_>, insets: &InsetsApi29<'_>) -> jni::errors::Result<Edges> {
        Ok([
            insets.top(env)?,
            insets.right(env)?,
            insets.bottom(env)?,
            insets.left(env)?,
        ])
    }
}

mod capture {
    //! Keep what the Activity's window shows out of screenshots, recordings,
    //! shared screens and the list of recent applications
    //! (`WindowManager.LayoutParams.FLAG_SECURE`).

    use std::sync::{Arc, Weak};

    use android_activity::AndroidApp;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::view::Window;
    use crate::owner::android::captures::CaptureExclusion;
    use crate::owner::android::main_thread::{self, PostFailure};
    use crate::owner::signal::OwnerSignal;

    /// `WindowManager.LayoutParams.FLAG_SECURE`.
    const FLAG_SECURE: i32 = 0x2000;

    /// Keep the window out of captures, or let them have it again: in the
    /// order asked, on Android's Java main thread, which owns the window's
    /// attributes. `AndroidApp::set_window_flags` would lock the loop's own
    /// thread out: a frame runs inside `poll_events`, which holds the lock it
    /// takes.
    ///
    /// The loop, woken through `signal`, draws the window again once `captures`
    /// has the answer.
    pub(super) fn exclude(
        app: &AndroidApp,
        captures: &Arc<CaptureExclusion>,
        signal: &Weak<OwnerSignal>,
        excluded: bool,
    ) {
        let Some(write) = captures.ask(excluded, web_time::Instant::now()) else {
            return;
        };
        let answer = |written: bool| {
            let (captures, signal) = (Arc::clone(captures), signal.clone());
            move || {
                captures.answered(write, written);
                if let Some(signal) = signal.upgrade() {
                    let _ = signal.wake();
                }
            }
        };
        let (written, not_written) = (answer(true), answer(false));
        let window_of = app.clone();
        main_thread::post(
            app,
            "the window's captures",
            move || {
                apply(&window_of, excluded).map_err(|error| error.to_string())?;
                written();
                Ok(())
            },
            move |failure: PostFailure| {
                tracing::warn!(
                    target: "flui_native::android",
                    ?failure,
                    excluded,
                    "what captures see of the window was not set"
                );
                not_written();
            },
        );
    }

    fn apply(app: &AndroidApp, excluded: bool) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let flags = if excluded { FLAG_SECURE } else { 0 };
            env.as_cast::<Window<'_>>(&window)?
                .set_flags(env, flags, FLAG_SECURE)?;
            Ok(())
        })
    }
}

mod screen {
    //! Keep the device's screen lit while the Activity's window is on it
    //! (`WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON`).

    use android_activity::AndroidApp;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::view::Window;
    use crate::owner::android::main_thread::{self, PostFailure};

    /// `WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON`.
    const FLAG_KEEP_SCREEN_ON: i32 = 0x80;

    /// An Activity whose window has the flag until this is dropped. The system
    /// heeds it only while that window is on the screen.
    #[derive(Debug)]
    pub(super) struct LitActivity(AndroidApp);

    impl LitActivity {
        pub(super) fn keep(app: &AndroidApp) -> Self {
            write(app, true);
            Self(app.clone())
        }
    }

    impl Drop for LitActivity {
        fn drop(&mut self) {
            write(&self.0, false);
        }
    }

    /// Set the flag or clear it: in the order asked, on Android's Java main
    /// thread, which owns the window's attributes.
    fn write(app: &AndroidApp, on: bool) {
        let window_of = app.clone();
        main_thread::post(
            app,
            "the window's screen",
            move || apply(&window_of, on).map_err(|error| error.to_string()),
            move |failure: PostFailure| {
                tracing::warn!(
                    target: "flui_native::android",
                    ?failure,
                    on,
                    "whether the window keeps the screen on was not set"
                );
            },
        );
    }

    fn apply(app: &AndroidApp, on: bool) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let flags = if on { FLAG_KEEP_SCREEN_ON } else { 0 };
            env.as_cast::<Window<'_>>(&window)?
                .set_flags(env, flags, FLAG_KEEP_SCREEN_ON)?;
            Ok(())
        })
    }
}

mod color_mode {
    //! Ask the Activity's window for a colour mode (`Window.setColorMode`,
    //! API 26+).

    use android_activity::AndroidApp;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::view::WindowApi26;

    /// Set the window's colour mode to the `ActivityInfo.COLOR_MODE_*` value
    /// `mode`. Must run on Android's Java main thread, which owns the window's
    /// attributes.
    pub(super) fn apply(
        app: &AndroidApp,
        mode: i32,
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            env.as_cast::<WindowApi26<'_>>(&window)?
                .set_color_mode(env, mode)?;
            Ok(())
        })
    }
}

mod unbuffered_input {
    //! Ask the Activity's decor view for unbuffered input
    //! (`View.requestUnbufferedDispatch(int)`, API 30+).

    use android_activity::AndroidApp;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::view::{ViewApi30, Window};

    /// Ask the decor view to take the `InputDevice.SOURCE_CLASS_*` mask
    /// `sources` as soon as the system has it, or to return to per-frame
    /// batches for `0`. The window's `ViewRootImpl` reads the request ahead of
    /// the native input queue. Must run on Android's Java main thread, which
    /// owns the view hierarchy.
    pub(super) fn apply(
        app: &AndroidApp,
        sources: i32,
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
            env.as_cast::<ViewApi30<'_>>(&decor)?
                .request_unbuffered_dispatch(env, sources)?;
            Ok(())
        })
    }
}

mod gesture_exclusion {
    //! Hand system-gesture exclusion rectangles to the Activity's decor view
    //! (`View.setSystemGestureExclusionRects`, API 29+).

    use android_activity::AndroidApp;
    use jni::objects::JList;

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::graphics::Rect;
    use crate::android_sdk::android::view::{ViewApi29, Window};
    use crate::android_sdk::java::util::{ArrayList, Collection};

    /// Replaces the decor view's exclusion rectangles with `rects` (`[left, top, right,
    /// bottom]` in the view's pixels). Must run on Android's Java main thread, which owns
    /// the view hierarchy.
    pub(super) fn apply(
        app: &AndroidApp,
        rects: &[[i32; 4]],
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
            let capacity = i32::try_from(rects.len()).unwrap_or(i32::MAX);
            let list = ArrayList::new(env, capacity)?;
            let collection = env.as_cast::<Collection<'_>>(&list)?;
            for &[left, top, right, bottom] in rects {
                let rect = Rect::new(env, left, top, right, bottom)?;
                collection.add(env, &rect)?;
            }
            let list = env.as_cast::<JList<'_>>(&list)?;
            env.as_cast::<ViewApi29<'_>>(&decor)?
                .set_system_gesture_exclusion_rects(env, &list)?;
            Ok(())
        })
    }
}

pub(crate) mod system_chrome {
    //! The status-bar icon appearance a window's content asks for.
    //!
    //! "Light status bars" in Android's vocabulary means a light bar background
    //! with dark icons, so [`SystemUiOverlayStyle::Dark`] sets the flag. With
    //! [`InsetsController`] it goes through
    //! `WindowInsetsController.setSystemBarsAppearance`; otherwise through the
    //! `SYSTEM_UI_FLAG_LIGHT_STATUS_BAR` visibility flag, which the floor (API 23)
    //! has. View calls run on the Java main thread, in submission order.

    use crate::android_sdk::android::app::Activity;
    use crate::android_sdk::android::view::{View, Window, WindowApi30};
    use android_activity::AndroidApp;

    use flui_platform::{PlatformSystemChrome, SystemUiOverlayStyle};

    use crate::version::gate::android::{AndroidApi, InsetsController};

    /// `WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS`.
    const APPEARANCE_LIGHT_STATUS_BARS: i32 = 0x8;
    /// `View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR`.
    const SYSTEM_UI_FLAG_LIGHT_STATUS_BAR: i32 = 0x2000;

    /// `PlatformSystemChrome` for the activity's window.
    pub struct AndroidSystemChrome {
        app: AndroidApp,
        api: AndroidApi,
    }

    impl std::fmt::Debug for AndroidSystemChrome {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("AndroidSystemChrome")
                .field("api", &self.api)
                .finish_non_exhaustive()
        }
    }

    /// The Activity's window styles the status bar over it.
    impl crate::host::Chrome<crate::owner::android::ActivityRef> for AndroidSystemChrome {
        fn for_window(
            window: &crate::owner::android::ActivityRef,
        ) -> std::rc::Rc<dyn PlatformSystemChrome> {
            std::rc::Rc::new(Self {
                app: window.app.clone(),
                api: window.api,
            })
        }
    }

    impl PlatformSystemChrome for AndroidSystemChrome {
        fn set_overlay_style(&self, style: SystemUiOverlayStyle) {
            let dark_icons = style == SystemUiOverlayStyle::Dark;
            let app = self.app.clone();
            let api = self.api;
            crate::owner::android::main_thread::run(
                &self.app,
                "status bar appearance",
                move || {
                    if let Err(error) = apply(&app, api, dark_icons) {
                        tracing::warn!(%error, "status bar appearance was not applied");
                    }
                },
            );
        }
    }

    /// Must run on the Java main thread.
    fn apply(
        app: &AndroidApp,
        api: AndroidApi,
        dark_icons: bool,
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            if api.since::<InsetsController>().is_some() {
                let controller = env
                    .as_cast::<WindowApi30<'_>>(&window)?
                    .get_insets_controller(env)?;
                if !controller.is_null() {
                    let appearance = if dark_icons {
                        APPEARANCE_LIGHT_STATUS_BARS
                    } else {
                        0
                    };
                    controller.set_system_bars_appearance(
                        env,
                        appearance,
                        APPEARANCE_LIGHT_STATUS_BARS,
                    )?;
                    return Ok(());
                }
            }
            let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
            let decor = env.as_cast::<View<'_>>(&decor)?;
            let flags = decor.get_system_ui_visibility(env)?;
            let flags = if dark_icons {
                flags | SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
            } else {
                flags & !SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
            };
            decor.set_system_ui_visibility(env, flags)?;
            Ok(())
        })
    }
}
