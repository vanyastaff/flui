//! The Android owner thread: the looper that polls `AndroidApp`, the Java view
//! that reports to it, and the lookup of the NDK functions it calls.
//!
//! - `looper`: `AndroidLoop`, the host's loop over `android-activity`, and the
//!   positions of the host table that read the loop's own state;
//! - [`java_host`]: the handshake with FLUI's Java classes in the APK, checked
//!   before the platform starts (ADR-0255 decision 5);
//! - [`intent`]: what an intent the Activity receives opens, read from the
//!   record `FluiHost` queues for it, and `documents`: the `content:`
//!   documents it names, opened off the owner thread and delivered in order;
//! - `java_clip`: `FluiClip`, a clip another application made, as the
//!   clipboard and a drop read it;
//! - `java_view`: `FluiView`, the Java side, and the queue of what it
//!   reported since the loop's last turn (ADR-0348);
//! - `activity`: the Activity reached through JNI, which every feature asks
//!   through the same call;
//! - `activity_results`: the requests the Activity takes for results and how
//!   each answer finds its request, and `result_bridge`, the Activity a
//!   capability provider reaches through them (ADR-0154 §9);
//! - [`activity_callbacks`]: the Activity's lifecycle callbacks as the looper
//!   hands them to the hook the table registers, and what it delivers for
//!   each;
//! - [`ndk`]: the API level and the NDK functions that exist only from a given
//!   level on, found by name when the platform is built;
//! - [`frame_clock`]: the choreographer's next frame, which paces the frames
//!   (ADR-0269);
//! - [`poll`]: how long one turn of the loop may block (ADR-0249).
//!
//! The window is the window feature's (`window::android`): the loop holds it as
//! an `ActivityWindow`, with the Activity's lifecycle facts (`ActivityFlags`)
//! it records. The input, the displays, the text input, the preferences, the
//! lifecycle, the clipboard and drag and drop are their features': the loop
//! holds what they made through the hooks the host's table fills
//! (`AndroidHost`), and the view serves several features, so what it hands a
//! feature's state is named by the table, not by the view.

#[cfg(target_os = "android")]
pub(crate) mod activity;
pub(crate) mod activity_callbacks;
#[cfg(any(target_os = "android", test))]
pub(crate) mod activity_results;
pub(crate) mod bridge_slot;
#[cfg(any(target_os = "android", test))]
pub(crate) mod captures;
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod documents;
pub(crate) mod frame_clock;
pub(crate) mod intent;
#[cfg(target_os = "android")]
pub(crate) mod java_clip;
pub(crate) mod java_host;
#[cfg(target_os = "android")]
pub(crate) mod java_view;
#[cfg(target_os = "android")]
mod launch;
#[cfg(target_os = "android")]
mod looper;
// The panic boundary it runs posted work inside exists on Android and, for
// its tests, on every native host; wasm32 has none.
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod main_thread;
// The one way a native method answers Java, and the view's installation, as
// state machines over their JNI calls; their tests run them inside the panic
// boundary, which wasm32 does not have.
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod native_call;
pub(crate) mod ndk;
pub(crate) mod poll;
// The queue of providers' work for the main thread, a model the host drives;
// its tests run on every host.
#[cfg(any(target_os = "android", test))]
pub(crate) mod posted_work;
#[cfg(target_os = "android")]
pub(crate) mod result_bridge;
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod view_install;
// The decisions `FluiActivity` applies, as data; their tests hold the Java
// side to them.
#[cfg(test)]
pub(crate) mod admission;
#[cfg(test)]
pub(crate) mod window_setup;

#[cfg(target_os = "android")]
pub(crate) use looper::{ActivityFlags, ActivityRef, ActivityWindow, AndroidLoop};

#[cfg(target_os = "android")]
pub(crate) use hooks::{
    ActivityInput, ActivityPreferences, AndroidHost, EventInputs, HostDisplays,
};

/// What the host's table fills for the loop.
#[cfg(target_os = "android")]
mod hooks {
    use std::rc::Rc;
    use std::sync::{Arc, Weak};

    use android_activity::AndroidApp;
    use android_activity::ndk::native_window::NativeWindow;
    use flui_platform::{DisplayId, DisplaySnapshot, FrameRateHint, PlatformInput};

    use super::activity_callbacks::ActivityCallbacks;
    use super::java_view::{InputMethod, JavaView, ViewTransfer};
    use super::ndk::SymbolSource;
    use crate::error::PlatformError;
    use crate::owner::app_delivery::AppDelivery;
    use crate::owner::notices::NoticeChannel;
    use crate::owner::signal::OwnerSignal;
    use crate::owner::sources::SystemPreferenceSource;
    use crate::owner::watch::Watch;
    use crate::version::gate::android::AndroidApi;

    /// What an Android host's table names for its owner thread (ADR-0151
    /// §10): the displays, the preference source, the notice channel, the
    /// meaning of the Activity's callbacks, the clipboard and the
    /// drag-and-drop transport the loop holds, and the features' objects
    /// `FluiView` hands what it reports. The owner reaches them through the
    /// hooks and names no feature.
    pub(crate) trait AndroidHost: 'static {
        /// What answers the input method's calls through a new view, one per
        /// view.
        fn input_method() -> Box<dyn InputMethod>;

        /// The displays of the platform on API level `api`, whose NDK
        /// functions `library` looks up and whose changes wake `owner`. The
        /// loop holds them for the table's displays position and hands them to
        /// its window.
        fn displays(
            api: AndroidApi,
            library: Arc<dyn SymbolSource>,
            owner: Weak<OwnerSignal>,
        ) -> Arc<dyn HostDisplays>;

        /// The clipboard of `app`'s Activity, made once per loop: the loop
        /// holds it and answers the table's clipboard position from it.
        fn clipboard(app: &AndroidApp, api: AndroidApi) -> Rc<dyn crate::NativeClipboard>;

        /// The drag-and-drop transport of `view`, `FluiView`'s Rust side,
        /// made as the view starts: the view hands it the drag events its
        /// Java side reports, and the loop answers the table's drag position
        /// from it.
        fn transfer(view: Weak<JavaView>) -> Arc<dyn ViewTransfer>;

        /// The system preference source of `app`'s Activity at `api`, for the
        /// table's preference position; `signal` wakes the owner when a read
        /// owes the application a delivery.
        fn preferences(
            app: &AndroidApp,
            api: AndroidApi,
            signal: &Arc<OwnerSignal>,
        ) -> Arc<dyn ActivityPreferences>;

        /// The channel the system's memory calls take to the
        /// application.
        fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel>;

        /// What each of the Activity's lifecycle callbacks means.
        fn activity() -> Box<dyn ActivityCallbacks>;

        /// The input of `app`'s queue: the loop hands it each event it
        /// drains and answers the table's input position.
        fn input(api: AndroidApi) -> Rc<dyn ActivityInput>;
    }

    /// What one of the Activity's events means; two inputs fit without
    /// allocating.
    pub(crate) type EventInputs = smallvec::SmallVec<[PlatformInput; 2]>;

    /// The input the Activity's queue carries, which the table makes
    /// ([`AndroidHost::input`]): the loop drains the queue and hands each
    /// event here, dispatches what comes back to its window, and asks for
    /// the contacts a lifecycle step strands to be ended. Nothing here runs
    /// user code.
    pub(crate) trait ActivityInput: Send + Sync {
        /// The kinds of the devices the events read so far came from.
        fn devices_present(&self) -> flui_platform::input::capabilities::PointerKindSet;

        /// What `event` means for a window at `scale`, read from `app`.
        fn motion(
            &self,
            app: &AndroidApp,
            event: &android_activity::input::MotionEvent<'_>,
            scale: flui_foundation::geometry::DevicePixelRatio,
        ) -> EventInputs;

        /// Whether `event` is a hover of TalkBack's explore by touch: its
        /// `MotionEvent` action code and position in pixels, which the loop
        /// offers the window's accessibility bridge before it reads the event
        /// as input.
        fn touch_exploration(
            &self,
            event: &android_activity::input::MotionEvent<'_>,
        ) -> Option<(i32, f32, f32)>;

        /// Whether `event` presses a key that acts on a field's text or caret:
        /// one the input method declined ends its composition.
        fn edits_text(&self, event: &android_activity::input::KeyEvent<'_>) -> bool;

        /// What `event` means; `composing` says whether the input method still
        /// composes, a declined key that acts on text having ended that.
        fn key(
            &self,
            app: &AndroidApp,
            event: &android_activity::input::KeyEvent<'_>,
            composing: bool,
        ) -> Option<PlatformInput>;

        /// What the decoding held that is due by the end of a drain.
        fn finish_drain(&self) -> EventInputs;

        /// End every contact: the Activity paused, lost focus or is
        /// destroyed.
        fn focus_lost(&self) -> EventInputs;

        /// The system gave the pointer capture (`held`) or ended it, which
        /// ends the contacts the locked pointer holds.
        fn pointer_capture_changed(&self, held: bool) -> EventInputs;

        /// End every contact: the native window it was drawn on is gone.
        fn capture_lost(&self) -> EventInputs;

        /// Read the system's scroll factors again for `app` at `api`: a
        /// setting or the configuration changed, or the Activity resumed.
        fn refresh_scroll_factors(&self, app: &AndroidApp, api: AndroidApi);
    }

    /// The system preference source the Android loop keeps (ADR-0172): read
    /// again on a configuration change, on `Start` and when `FluiView`
    /// reports a changed setting, and by the table's preference position.
    pub(crate) trait ActivityPreferences: SystemPreferenceSource + Send + Sync {
        /// When a read that failed is due again; the looper polls no longer
        /// than that. `None` for a healthy source and for one whose retries
        /// ran out.
        fn retry_deadline(&self) -> Option<web_time::Instant>;

        /// A change notice arrived (a configuration change, `FluiView`'s
        /// report, `Start`): a source whose retries ran out reads again. The
        /// loop calls it before it reads on the notice.
        fn notice(&self);

        /// Whether the Activity's configuration is in night mode now (the
        /// system dark theme, or the app's override of it), as the source
        /// reads it; the window reports it as its appearance.
        ///
        /// # Errors
        /// The Java read failed.
        fn night_mode(&self) -> Result<bool, flui_platform::PreferenceQueryError>;

        /// Device pixels per logical pixel, from the Activity's display
        /// metrics, as the source reads them.
        ///
        /// # Errors
        /// The Java read failed or reported no usable density.
        fn pixel_ratio(
            &self,
        ) -> Result<flui_foundation::geometry::DevicePixelRatio, flui_platform::PreferenceQueryError>;

        /// The touch gesture geometry the system's view configuration
        /// reports now, which the window answers its presentation's query
        /// with.
        ///
        /// # Errors
        /// The Java read failed or reported an invalid geometry.
        fn gesture_geometry(
            &self,
        ) -> Result<flui_platform::GestureGeometry, flui_platform::PreferenceQueryError>;
    }

    /// The device's displays as the loop and its window reach them, which the
    /// table makes ([`AndroidHost::displays`]).
    pub(crate) trait HostDisplays: Send + Sync {
        /// The snapshot: the kept one while nothing announced a change, a
        /// fresh sample of `app`'s displays otherwise.
        ///
        /// # Errors
        /// [`PlatformError::Displays`] when the sample cannot be read or the
        /// snapshot revision space is used up.
        fn snapshot(&self, app: &AndroidApp) -> Result<DisplaySnapshot, PlatformError>;

        /// The display state may have changed (configuration change, resume):
        /// read it again at the next owner turn, which this asks for.
        fn invalidate(&self);

        /// The display the Activity was on at the last sample.
        fn activity_display(&self) -> Option<DisplayId>;

        /// Whether the highest rate of the Activity's display changed since
        /// this was last asked; reading clears it.
        fn take_max_rate_change(&self) -> bool;

        /// Ask the system for the refresh rate `hint` names on `window`, if
        /// this system has the request.
        fn request_frame_rate(&self, window: &NativeWindow, hint: FrameRateHint);

        /// The window's `frame_rate_hint` capability: `Native` exactly where
        /// this system takes a refresh-rate request (`ANativeWindow_setFrameRate`,
        /// API 30).
        fn frame_rate_hint(&self) -> flui_platform::Availability;

        /// `WindowManager.isCrossWindowBlurEnabled` at the last sample: the
        /// device blurs behind windows now. False below API 31 and before the
        /// first sample.
        fn cross_window_blur(&self) -> bool;

        /// Watch the refresh rate where the system reports it, on the thread
        /// whose looper runs the app, until the watch is dropped on that
        /// thread.
        fn observe(&self) -> Watch;
    }
}

/// What `FluiView` reports of its editor after an input method edit
/// (`nativeImeState`): the text it holds and the raw offsets of `Selection`
/// and the composing span (`-1` for none), as Java counts them, in UTF-16 code
/// units.
#[cfg(target_os = "android")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditorState {
    /// The view's text.
    pub(crate) text: String,
    /// `Selection.getSelectionStart`: the selection's anchor.
    pub(crate) selection_start: i32,
    /// `Selection.getSelectionEnd`: the selection's moving end.
    pub(crate) selection_end: i32,
    /// `BaseInputConnection.getComposingSpanStart`.
    pub(crate) composition_start: i32,
    /// `BaseInputConnection.getComposingSpanEnd`.
    pub(crate) composition_end: i32,
}

/// The identity of one window of the Activity: the window the Activity's next
/// surface brings never takes an earlier one's, so what a feature keeps of a
/// window, or a reply made for it, cannot reach the window after it.
///
/// It is the window's [`WindowId`](flui_platform::WindowId), which the loop
/// issues.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ActivityWindowId(flui_platform::WindowId);

impl ActivityWindowId {
    /// The window's platform id.
    pub(crate) const fn window(self) -> flui_platform::WindowId {
        self.0
    }
}

/// The identities the loop issues, in increasing order, without wrapping:
/// once the last is issued, no window opens. Held by the owner-local loop
/// (ADR-0327 §1).
#[derive(Debug, Default)]
pub(crate) struct ActivityWindowIds(flui_platform::WindowIdMint);

impl ActivityWindowIds {
    /// The next identity.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`](flui_foundation::IdExhausted) once the space is used
    /// up, for good.
    pub(crate) fn next(&self) -> Result<ActivityWindowId, flui_foundation::IdExhausted> {
        self.0.next().map(ActivityWindowId)
    }
}

#[cfg(target_os = "android")]
pub(crate) use counted::CountedDelivery;
pub(crate) use counted::window_delivery;

/// The Activity window's counted delivery and its one constructor, in a
/// module of their own: the type's field is private to it, so nothing else
/// in the crate makes one.
mod counted {
    use std::rc::Rc;

    use flui_platform::WindowHandler;
    use flui_platform::input::capabilities::InputCapabilities;

    use crate::owner::wake_deadline::FrameCount;
    use crate::owner::window_delivery::WindowDelivery;

    /// The Activity window's delivery whose frames count into the loop's
    /// count: the only form the window is built from (`AndroidWindow::new`
    /// takes it), so no frame of it goes uncounted. Made by
    /// [`window_delivery`].
    pub(crate) struct CountedDelivery(WindowDelivery);

    impl CountedDelivery {
        /// The delivery, for the window that holds it.
        pub(crate) fn into_inner(self) -> WindowDelivery {
            self.0
        }
    }

    /// The delivery of the Activity's window opened with `handler`, whose
    /// input gives it `capabilities`: each frame the handler runs raises
    /// `frames`, the loop's count, which arms a delivered wake deadline again
    /// only after a frame ran (`WakeDeadline`).
    pub(crate) fn window_delivery(
        handler: Rc<dyn WindowHandler>,
        capabilities: InputCapabilities,
        frames: FrameCount,
    ) -> CountedDelivery {
        CountedDelivery(WindowDelivery::counting_frames(
            handler,
            capabilities,
            frames,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::ActivityWindowIds;

    /// A frame the window's handler runs raises the loop's count, and a
    /// declined one does not, so the loop's wake deadline tells a frame that
    /// served it from a request that reached nothing. The window takes only a
    /// `CountedDelivery`, so this is the delivery it holds. Red-check: build
    /// the delivery with `WindowDelivery::new`.
    /// ```diff
    /// src/owner/android.rs
    /// -        CountedDelivery(WindowDelivery::counting_frames(
    /// -            handler,
    /// -            capabilities,
    /// -            frames,
    /// -        ))
    /// +        CountedDelivery(WindowDelivery::new(handler, capabilities))
    /// ```
    #[test]
    fn a_window_frame_raises_the_loop_count() {
        use flui_platform::input::capabilities::InputCapabilities;
        use flui_platform::{EventTime, FrameRequest};
        use flui_testing::window_handler::RecordingWindowHandler;

        use crate::owner::wake_deadline::FrameCount;

        let handler = RecordingWindowHandler::new();
        let frames = FrameCount::default();
        let delivery = super::window_delivery(
            handler.clone(),
            InputCapabilities::UNAVAILABLE,
            frames.clone(),
        )
        .into_inner();
        delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(1)));
        assert_eq!(frames.get(), 0, "a declined frame ran nothing");
        handler.react_to_frame(|_| {});
        delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(2)));
        assert_eq!(frames.get(), 1, "a frame that ran is counted");
    }

    /// Each window of the Activity gets an identity no other had; that the
    /// space is refused at its end, never wrapped, is the mint's
    /// (`flui_platform::WindowIdMint`).
    #[test]
    fn activity_window_identities_never_repeat() {
        let ids = ActivityWindowIds::default();
        let first = ids.next().expect("the first identity");
        let second = ids.next().expect("the second identity");
        assert_ne!(first, second);
        assert_ne!(first.window(), second.window());
    }
}
