//! Backend conformance (ADR-0215 §7) over the pure decoders every backend
//! shares, and over the headless backend's delivery path.
//!
//! Each native backend copies its OS events into the shared pointer
//! assembly's `NativeReading`s on its own clock and claims its availability
//! table. [`SharedAssembly`] is that decoder with one backend's clock shape,
//! contact kinds and table, so Linux CI runs the table for Win32, AppKit,
//! UIKit, Android and the web; the OS translation in front of it runs only on
//! a native host. The headless backend runs the same decoder and delivers its
//! output through a real window's input callback, after the capability
//! snapshot that window reports.
//!
//! Each row of the table also fails against a deliberately broken backend
//! ([`Fault`]), so a row that cannot fail is caught.
//!
//! The recording rows deliver each backend's session through the delivery
//! code that journals it, with a capture of that backend installed, and replay
//! what it journaled on the headless host (`recordings`); their faults break
//! what the backend does with its journal or its delivery. The real Win32 and
//! X11 windows fail those rows as not driven: what they would deliver is what
//! their OS reports, which a test cannot script.

// The journal's capture is compiled with debug assertions only.
#[cfg(debug_assertions)]
#[path = "backend_conformance/recordings.rs"]
mod recordings;

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, Point};
use flui_native::haptics::degradation::{
    AndroidHapticsApi, AndroidVibrator, CoreHapticsEngine, PenController, PenWaveform,
    WebVibration, android_feedback, android_pattern, ios_feedback, ios_pattern, macos_feedback,
    macos_pattern, web_feedback, web_pattern, windows_capabilities, windows_feedback,
    windows_pattern,
};
use flui_native::input::android::keys as android_keys;
use flui_native::input::apple::keys::{keycode_to_key, kvk};
use flui_native::input::assembly::{
    ClockChoice, ContactRegistry, CounterAnchor, DecodeError, GestureComponent, GestureDelta,
    GesturePhase, GestureReading, NativeCancel, NativeClock, NativeContact, NativeDevice,
    NativeReading, NativeSurface, NativeTime, QpcTicks, ReadingAction, ReadingTime, ScrollPhases,
    ScrollReading, decode,
};
use flui_native::input::availability::{
    self as input_availability, AndroidInputApis, WaylandInputGlobals,
};
use flui_native::input::linux::wayland::wire::WireTime;
use flui_native::input::linux::x11::decode as x11;
use flui_native::input::linux::xkb as x11_keys;
use flui_native::input::linux::xkb::{key_of, keysym as xkb_keysym};
use flui_native::input::web::keys::key_composition;
use flui_native::input::windows::keys::vk_to_key;
use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
#[cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]
use flui_native::text::conformance::TextInputV3;
use flui_native::text::conformance::{
    AndroidMirror, AppKitClient, TsfDocument, WebEditContext, WebTextarea,
};
use flui_native::{HostWindow, OwnerPlatform, Platform as _};
use flui_platform::Availability;
use flui_platform::EventTime;
use flui_platform::WindowOptions;
use flui_platform::haptics::{
    HapticCapabilities, HapticOutcome, HapticPattern, HapticRequest, HapticTicket, PatternPlayback,
};
use flui_platform::input::capabilities::InputCapabilities;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_platform::input::pointer::{
    CancelReason, PenTool, PointerButton, PointerEvent, PointerId, PointerKind, PointerPosition,
    PointerRole, PointerSource, ScrollDelta, ScrollEvent, ScrollPrecision, ScrollUnit,
};
use flui_platform::input::regions::{CaptionButton, InputRegionKind, ResizeEdge};
use flui_platform::text::store::{
    LockGrant, LockTiming, TextStore,
    utf16::{Utf16Offset, Utf16Range},
};
use flui_platform::transfer::drag::{DragError, OsDragRequest, OsDragStart, PlatformDragSource};
use flui_platform::{
    HapticFeedback, Unsupported, UnsupportedReason, haptics::PlatformHaptics,
    input::pointer::DeviceId,
};

/// What a table answers for a request its actuator cannot play: this device
/// has none for it.
const NO_ACTUATOR: HapticOutcome =
    HapticOutcome::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisDevice));
use flui_native::journal::codec::Backend;
use flui_platform::PlatformInput;
use flui_testing::backend_conformance::HostInput;
use flui_testing::backend_conformance::{
    BackendUnderTest, ClockProfile, CompositionStep, ContactAction, ContactStep, KeyStep, PanStep,
    PinchChange, PinchStep, Recorded, RecordingReplay, RowOutcome, Stamp, Step, StepKey, StepPhase,
    TextInputPath, assert_backend_conforms, run_backend_conformance,
};

const PEN: PointerKind = PointerKind::Pen { tool: PenTool::Tip };
/// Why the Linux input-method rows do not run on another host's build: the
/// `zwp_text_input_v3` path is compiled for Linux only.
const NO_LINUX_HOST: &str = "built without a Linux host";
const GESTURE: NativeContact = NativeContact(u64::MAX - 1);
/// Where every backend's event epoch starts, so no stamp saturates at zero.
const EPOCH: EventTime = EventTime::from_nanos(1_000_000_000);
/// Win32's `QueryPerformanceFrequency` on current hardware.
const QPC_HZ: u64 = 10_000_000;

/// The clock a backend's readings carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockShape {
    /// Win32: the 32-bit millisecond tick with the 64-bit uptime read on
    /// arrival, and the performance counter on pointer messages.
    TickAndCounter,
    /// AppKit, UIKit and the web: seconds of uptime as `f64`.
    UptimeSeconds,
    /// Android, which places its uptime nanoseconds itself, and headless:
    /// already on the event epoch.
    Epoch,
    /// Wayland: the compositor's 32-bit millisecond stamp with the monotonic
    /// clock read on arrival, and no counter.
    Tick,
}

/// What one backend's OS layer feeds the shared decoder.
#[derive(Debug, Clone, Copy)]
struct Profile {
    clock: ClockShape,
    kinds: &'static [PointerKind],
    names_devices: bool,
    capabilities: InputCapabilities,
    /// The degradation table its haptic actuator plays by; `None` for a
    /// backend whose windows have no actuator.
    haptics: Option<HapticsTable>,
    /// When its windows start an OS drag session, for a backend that does.
    drag: Option<OsDragStart>,
    /// The shared key decoder its OS layer feeds, for a backend that has one.
    keys: Option<KeyDecoder>,
    /// The input method path its IME rows drive.
    ime: Ime,
    /// The backend its native journal names in each recording's header.
    journal: Backend,
}

/// A shared key decoder: Win32's virtual-key table, AppKit's key-code
/// table, XKB's keysym table, or the web's rule for a key of the input
/// method (its key names come from the DOM, not a table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyDecoder {
    Win32,
    AppKit,
    Xkb,
    Web,
    Android,
}

/// The input method path a backend's IME rows drive (ADR-0090): its
/// platform's events for each composition step, into the edits the backend's
/// client makes of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ime {
    /// `zwp_text_input_v3`'s events into the Linux hosts' client: Wayland's
    /// own, and X11's IBus, Fcitx5 and XIM contexts, which the X11 host
    /// translates into the same events (`text::linux::x11`).
    TextInputV3,
    /// AppKit's `NSTextInputClient` verbs into the Apple client: a commit
    /// inserts the committed text.
    AppKit,
    /// UIKit's `UITextInput` verbs into the same client: a commit unmarks the
    /// text it marked last.
    UiKit,
    /// `InputConnection`'s edits of `FluiView`'s editor, which the view reports
    /// and the owner replays into the store through the mirror.
    Android,
    /// The browser's `EditContext` on the canvas: a `textupdate` for each
    /// change of the composing text, then `compositionend`.
    WebEditContext,
    /// A hidden `<textarea>` where the browser has no `EditContext`: an
    /// `input` for each change of its value, then `compositionend`.
    WebTextarea,
    /// A TSF text service's edits of the Windows host's document: each step
    /// under one read-write lock, `SetText` and the composition sink.
    Tsf,
    /// No input method, and why.
    None(&'static str),
}

/// The field a backend's input method path edits.
enum ImeField {
    #[cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]
    TextInputV3(TextInputV3),
    Apple(AppKitClient),
    Android(AndroidMirror, Editable),
    Tsf(TsfDocument, Editable),
    WebEditContext(WebEditContext, Editable),
    WebTextarea(WebTextarea, Editable),
}

/// A backend's input method path and the field it focused.
struct ImeDriver {
    path: Ime,
    fault: Option<Fault>,
    field: Option<ImeField>,
    /// The composing text the last preedit step named.
    preedit: &'static str,
}

impl ImeDriver {
    const fn new(path: Ime, fault: Option<Fault>) -> Self {
        Self {
            path,
            fault,
            field: None,
            preedit: "",
        }
    }

    fn restart(&mut self) {
        self.field = None;
        self.preedit = "";
    }

    fn focus(&mut self, store: Rc<dyn TextStore>) -> TextInputPath {
        self.restart();
        let field = match self.path {
            #[cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]
            Ime::TextInputV3 => ImeField::TextInputV3(TextInputV3::focus(store)),
            #[cfg(not(all(target_os = "linux", any(feature = "wayland", feature = "x11"))))]
            Ime::TextInputV3 => return TextInputPath::None(NO_LINUX_HOST),
            Ime::AppKit | Ime::UiKit => ImeField::Apple(AppKitClient::focus(store)),
            Ime::Android => {
                let mirror = AndroidMirror::focus(store);
                let editable = Editable::holding(mirror.text());
                ImeField::Android(mirror, editable)
            }
            Ime::Tsf => {
                let editable = Editable::reading(&store);
                ImeField::Tsf(TsfDocument::focus(store), editable)
            }
            Ime::WebEditContext => {
                let editable = Editable::reading(&store);
                ImeField::WebEditContext(WebEditContext::focus(store), editable)
            }
            Ime::WebTextarea => {
                let editable = Editable::reading(&store);
                ImeField::WebTextarea(WebTextarea::focus(store), editable)
            }
            Ime::None(why) => return TextInputPath::None(why),
        };
        self.field = Some(field);
        TextInputPath::Focused
    }

    /// `step`'s reading, once a field is focused.
    fn reading(&self, step: CompositionStep) -> Option<CompositionStep> {
        self.field.is_some().then_some(step)
    }

    /// Send the focused field's client the events `step` is on the path.
    fn apply(&mut self, step: CompositionStep) {
        let fault = self.fault;
        let preedit = self.preedit;
        if let CompositionStep::Preedit { text, .. } = step {
            self.preedit = text;
        }
        match (self.field.as_mut(), self.path) {
            #[cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]
            (Some(ImeField::TextInputV3(field)), _) => match step {
                CompositionStep::Preedit { text, caret } => {
                    if fault == Some(Fault::ImeStepInTwoEdits) {
                        field.done();
                    }
                    let cursor = i32::try_from(byte_offset(text, caret)).expect("a short preedit");
                    field.preedit_string(Some(text), cursor, cursor);
                    field.done();
                }
                CompositionStep::Commit { text } => {
                    field.commit_string(Some(text));
                    if fault == Some(Fault::ImeCommitKeepsComposing) {
                        field.preedit_string(Some(text), 0, 0);
                    }
                    field.done();
                }
                _ => field.done(),
            },
            (Some(ImeField::Apple(field)), path) => match step {
                CompositionStep::Preedit { text, caret } => {
                    field.set_marked_text(text, caret..caret, None);
                }
                CompositionStep::Commit { text } if path == Ime::UiKit => {
                    if text != preedit {
                        let end = text.encode_utf16().count();
                        field.set_marked_text(text, end..end, None);
                    }
                    field.unmark_text();
                }
                CompositionStep::Commit { text } => field.insert_text(text, None),
                _ if fault == Some(Fault::ImeCancelCommits) => field.insert_text(preedit, None),
                _ => field.set_marked_text("", 0..0, None),
            },
            (Some(ImeField::Android(mirror, editable)), _) => {
                let _ = editable.compose(step);
                mirror.report(
                    &editable.text(),
                    (editable.caret, editable.caret),
                    editable.composing,
                );
            }
            (Some(ImeField::Tsf(document, editable)), _) => {
                let (start, end) = editable
                    .composing
                    .unwrap_or((editable.caret, editable.caret));
                let text = editable.compose(step);
                let (caret, composing) = (editable.caret, editable.composing);
                let ends = !matches!(step, CompositionStep::Preedit { .. });
                document.edit(move |session| {
                    // A commit of the composing text replaces nothing.
                    if !(ends && text == preedit) {
                        session.set_text(start, end, text);
                    }
                    match composing {
                        Some((start, end)) => session.update_composition(start, end),
                        None if fault != Some(Fault::ImeEndLost) => session.end_composition(),
                        None => {}
                    }
                    session.set_caret(caret);
                });
            }
            (Some(ImeField::WebEditContext(context, editable)), _) => {
                let (start, end) = editable
                    .composing
                    .unwrap_or((editable.caret, editable.caret));
                let text = editable.compose(step);
                // The browser updates the text only when the step changes it.
                if !matches!(step, CompositionStep::Commit { text } if text == preedit) {
                    let caret = editable.caret;
                    context.text_update(start..end, text, caret..caret, true);
                }
                if !matches!(step, CompositionStep::Preedit { .. })
                    && fault != Some(Fault::ImeEndLost)
                {
                    context.composition_end();
                }
            }
            (Some(ImeField::WebTextarea(area, editable)), _) => {
                let _ = editable.compose(step);
                let (value, caret) = (editable.text(), editable.caret);
                area.input(&value, caret..caret, true);
                if !matches!(step, CompositionStep::Preedit { .. })
                    && fault != Some(Fault::ImeEndLost)
                {
                    area.input(&value, caret..caret, false);
                }
            }
            (None, _) => {}
        }
    }
}

/// `FluiView`'s editor as `BaseInputConnection` edits it, in UTF-16 code
/// units: `setComposingText` replaces the composing span (the caret when
/// none) and composes what it put there, `commitText` replaces it and ends
/// the composition.
struct Editable {
    units: Vec<u16>,
    composing: Option<(usize, usize)>,
    caret: usize,
}

impl Editable {
    fn holding(text: &str) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        Self {
            caret: units.len(),
            units,
            composing: None,
        }
    }

    /// The editor holding `store`'s text, the caret at its end.
    fn reading(store: &Rc<dyn TextStore>) -> Self {
        let text = Rc::new(RefCell::new(String::new()));
        let out = Rc::clone(&text);
        let _granted = store
            .request_lock(
                LockGrant::read(move |session| {
                    let all = Utf16Range::try_new(Utf16Offset::new(0), session.document_len())
                        .expect("a document starts at 0");
                    *out.borrow_mut() = session.text(all).expect("the whole document reads");
                }),
                LockTiming::Sync,
            )
            .expect("a free store grants a sync read");
        let text = text.take();
        Self::holding(&text)
    }

    /// Edit the editor as the input method's `step` does; the text the step
    /// puts in the composing span's place.
    fn compose(&mut self, step: CompositionStep) -> &'static str {
        match step {
            CompositionStep::Preedit { text, caret } => {
                self.set_composing_text(text, caret);
                text
            }
            CompositionStep::Commit { text } => {
                self.commit_text(text);
                text
            }
            _ => {
                self.set_composing_text("", 0);
                ""
            }
        }
    }

    fn text(&self) -> String {
        String::from_utf16(&self.units).expect("the editor holds whole scalars")
    }

    fn replace_composing(&mut self, text: &str) -> usize {
        let (start, end) = self.composing.unwrap_or((self.caret, self.caret));
        let inserted: Vec<u16> = text.encode_utf16().collect();
        let len = inserted.len();
        self.units.splice(start..end, inserted);
        self.caret = start + len;
        start
    }

    fn set_composing_text(&mut self, text: &str, caret: usize) {
        let start = self.replace_composing(text);
        let len = text.encode_utf16().count();
        self.composing = (len > 0).then_some((start, start + len));
        self.caret = start + caret;
    }

    fn commit_text(&mut self, text: &str) {
        self.replace_composing(text);
        self.composing = None;
    }
}

#[cfg(all(target_os = "linux", any(feature = "wayland", feature = "x11")))]
/// The byte offset of the UTF-16 offset `units` into `text`.
fn byte_offset(text: &str, units: usize) -> usize {
    let mut counted = 0;
    for (at, scalar) in text.char_indices() {
        if counted >= units {
            return at;
        }
        counted += scalar.len_utf16();
    }
    text.len()
}

const ALL_KINDS: &[PointerKind] = &[PointerKind::Touch, PointerKind::Mouse, PEN];

fn win32() -> Profile {
    Profile {
        clock: ClockShape::TickAndCounter,
        kinds: ALL_KINDS,
        names_devices: true,
        capabilities: input_availability::windows(true),
        haptics: Some(HapticsTable::Win32 { pen: false }),
        drag: Some(input_availability::DESKTOP_DRAG_START),
        keys: Some(KeyDecoder::Win32),
        ime: Ime::Tsf,
        journal: Backend::Win32,
    }
}

/// Win32 with a haptic pen in range of the window.
fn win32_pen() -> Profile {
    Profile {
        haptics: Some(HapticsTable::Win32 { pen: true }),
        ..win32()
    }
}

fn appkit() -> Profile {
    Profile {
        clock: ClockShape::UptimeSeconds,
        kinds: &[PointerKind::Mouse, PEN],
        names_devices: false,
        capabilities: input_availability::macos(),
        haptics: Some(HapticsTable::AppKit),
        drag: None,
        keys: Some(KeyDecoder::AppKit),
        ime: Ime::AppKit,
        journal: Backend::AppKit,
    }
}

fn uikit() -> Profile {
    Profile {
        clock: ClockShape::UptimeSeconds,
        kinds: &[PointerKind::Touch, PEN],
        names_devices: false,
        capabilities: input_availability::ios(),
        haptics: Some(HapticsTable::UiKit),
        drag: None,
        keys: None,
        ime: Ime::UiKit,
        journal: Backend::UiKit,
    }
}

fn android() -> Profile {
    Profile {
        clock: ClockShape::Epoch,
        kinds: ALL_KINDS,
        names_devices: true,
        capabilities: input_availability::android(AndroidInputApis {
            gesture_exclusion: true,
            touchpad_gestures: true,
            drag_source: true,
        }),
        haptics: Some(HapticsTable::Android),
        drag: Some(input_availability::DESKTOP_DRAG_START),
        keys: Some(KeyDecoder::Android),
        ime: Ime::Android,
        journal: Backend::Android,
    }
}

/// Android below API 24, where `FluiView` has no `startDragAndDrop`: every
/// drag stays in its window.
fn android_api_23() -> Profile {
    Profile {
        capabilities: input_availability::android(AndroidInputApis::default()),
        drag: None,
        ..android()
    }
}

/// Android whose `FluiView` could not be installed: no outgoing drag.
fn android_without_view() -> Profile {
    Profile {
        capabilities: input_availability::android(AndroidInputApis {
            gesture_exclusion: true,
            touchpad_gestures: true,
            drag_source: false,
        }),
        drag: None,
        ..android()
    }
}

fn web() -> Profile {
    Profile {
        clock: ClockShape::UptimeSeconds,
        kinds: ALL_KINDS,
        names_devices: false,
        capabilities: input_availability::web(false),
        haptics: Some(HapticsTable::Web),
        drag: Some(input_availability::WEB_DRAG_START),
        keys: Some(KeyDecoder::Web),
        ime: Ime::WebEditContext,
        journal: Backend::Web,
    }
}

/// A browser with no `EditContext`: the field's store
/// is served through a hidden textarea.
fn web_textarea() -> Profile {
    Profile {
        ime: Ime::WebTextarea,
        ..web()
    }
}

/// A Wayland window on a compositor with `wl_data_device_manager` (version 3),
/// `tablet-v2` and
/// `pointer-gestures` (version 3): its seats name every device, its stamps are the
/// compositor's milliseconds, its keys come through XKB's keysyms, and a
/// desktop window has no haptic actuator and starts drag sessions when the
/// pointer leaves it.
fn wayland() -> Profile {
    Profile {
        clock: ClockShape::Tick,
        kinds: ALL_KINDS,
        names_devices: true,
        capabilities: input_availability::wayland(WaylandInputGlobals {
            data_device: true,
            tablet: true,
            pointer_gestures: true,
            pointer_gesture_hold: true,
        }),
        haptics: None,
        drag: Some(input_availability::DESKTOP_DRAG_START),
        keys: Some(KeyDecoder::Xkb),
        ime: Ime::TextInputV3,
        journal: Backend::Wayland,
    }
}

/// `profile` once its backend starts OS drag sessions at `start`.
fn with_os_drag(profile: Profile, start: OsDragStart) -> Profile {
    let c = profile.capabilities;
    Profile {
        drag: Some(start),
        capabilities: InputCapabilities::builder()
            .pen(c.pen())
            .precise_scroll(c.precise_scroll())
            .trackpad_gestures(c.trackpad_gestures())
            .touchpad_hold(c.touchpad_hold())
            .touchpad_swipe(c.touchpad_swipe())
            .system_gesture_exclusion(c.input_region(InputRegionKind::SystemGestureExclusion))
            .window_move(c.input_region(InputRegionKind::WindowMove))
            .window_resize(c.input_region(InputRegionKind::WindowResize(ResizeEdge::Top)))
            .caption_buttons(c.input_region(InputRegionKind::CaptionButton(CaptionButton::Close)))
            .outgoing_drag(Availability::Native)
            .build(),
        ..profile
    }
}

/// A broken backend: each breaks the rule one row pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Releases decode to nothing.
    DropRelease,
    /// Every contact is labelled alike.
    OneLabel,
    /// Device labels are dropped.
    NoDevice,
    /// The clock runs at twice the OS's rate.
    SkewedClock,
    /// An `Up` keeps its reading's raw time, before the contact's last.
    Unfloored,
    /// The tick is read without the uptime that places it across the wrap.
    TickOnly,
    /// The performance counter is dropped.
    CoarseOnly,
    /// Each reading is stamped on its own best clock before decoding, so a
    /// sequence or device switches clocks.
    StampEachReading,
    /// Scrolls carry no phase.
    UnphasedPan,
    /// Pinch readings after the first carry no focal point.
    FrozenFocal,
    /// The menu key decodes to no key at all.
    MenuKeyUnidentified,
    /// A key during a composition is read only from what its event says.
    ComposingKeyFromEventOnly,
    /// An undecodable position is read as the origin.
    LenientDecode,
    /// A platform cancel is rewritten to `Claimed` after decoding: a reading
    /// cannot carry it (`NativeCancel` has no such reason).
    ClaimedCancel,
    /// Claims pen input it does not deliver as unavailable.
    UnderclaimedPen,
    /// Claims precise scrolling it has no path for.
    OverclaimedScroll,
    /// Claims no trackpad gestures, yet delivers them.
    UnderclaimedGestures,
    /// The actuator queues requests itself.
    QueuingActuator,
    /// Semantic feedback reports a fallback.
    FeedbackFallsBack,
    /// A source the actuator does not know is refused.
    StaleSourceRefused,
    /// The actuator claims exact patterns it falls back from.
    OverclaimedPatterns,
    /// Claims outgoing drags with no drag source behind the claim.
    OverclaimedDrag,
    /// The drag source starts its sessions at the other moment than the backend declares.
    WrongDragTiming,
    /// A commit sends the preedit again, so the composition stays.
    ImeCommitKeepsComposing,
    /// A cancel commits the composing text.
    ImeCancelCommits,
    /// A preedit reaches the field as two edits: the old one cleared, then
    /// the new one.
    ImeStepInTwoEdits,
    /// `compositionend` never reaches the field, so the composition stays.
    ImeEndLost,
    /// The backend installs its journal's capture after its platform and
    /// window are made, so their streams report to no capture.
    JournalInstalledLate,
    /// The backend's journal redacts text and display names, which a replay
    /// cannot give back.
    RedactingJournal,
    /// The backend never delivers the reopen its OS reports.
    ReopenUntranslated,
}

/// The degradation table a backend's window actuator plays by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HapticsTable {
    /// The window's actuator is the pen in range of it (ADR-0210 §5), for
    /// a request with no source or a stale one: with `pen`, one that lists
    /// every waveform the table uses and takes an intensity; without one,
    /// nothing plays (`InputHapticsManager` is unpublished).
    Win32 {
        pen: bool,
    },
    AppKit,
    /// iOS 17.5+, with a running Core Haptics engine.
    UiKit,
    /// API 34 with every primitive and amplitude control.
    Android,
    /// Chromium with user activation.
    Web,
}

/// A window actuator that plays by its backend's degradation table.
struct TableHaptics {
    table: HapticsTable,
    fault: Option<Fault>,
}

impl TableHaptics {
    fn vibrator() -> AndroidVibrator {
        AndroidVibrator::new(
            AndroidHapticsApi::SegmentFeedback,
            false,
            vec![1, 2, 7, 8],
            true,
        )
    }

    fn pen(pen: bool) -> Option<PenController> {
        pen.then(|| {
            PenController::new(
                vec![
                    PenWaveform::Click,
                    PenWaveform::Press,
                    PenWaveform::Release,
                    PenWaveform::BuzzContinuous,
                    PenWaveform::Success,
                    PenWaveform::Error,
                ],
                true,
            )
        })
    }
}

impl PlatformHaptics for TableHaptics {
    fn perform(&self, _feedback: HapticFeedback) {}

    fn perform_with(&self, kind: HapticFeedback, request: &HapticRequest) -> HapticOutcome {
        match self.fault {
            Some(Fault::QueuingActuator) => {
                return HapticOutcome::Queued(HapticTicket::new(NonZeroU64::MIN));
            }
            Some(Fault::FeedbackFallsBack) => return HapticOutcome::FellBack,
            Some(Fault::StaleSourceRefused) if request.source.is_some() => {
                return Unsupported::new(UnsupportedReason::Unavailable).into();
            }
            _ => {}
        }
        match self.table {
            HapticsTable::Win32 { pen } => windows_feedback(kind, Self::pen(pen).as_ref())
                .map_or(NO_ACTUATOR, |(_, outcome)| outcome),
            HapticsTable::AppKit => macos_feedback(kind).1,
            HapticsTable::UiKit => ios_feedback(kind, true).1,
            HapticsTable::Android => android_feedback(kind, AndroidHapticsApi::SegmentFeedback).1,
            HapticsTable::Web => web_feedback(kind, WebVibration::Available)
                .map_or(NO_ACTUATOR, |(_, outcome)| outcome),
        }
    }

    fn play(
        &self,
        pattern: &HapticPattern,
        _fallback: HapticFeedback,
        _request: &HapticRequest,
    ) -> HapticOutcome {
        match self.table {
            HapticsTable::Win32 { pen } => windows_pattern(pattern, Self::pen(pen).as_ref())
                .map_or(NO_ACTUATOR, |(_, outcome)| outcome),
            HapticsTable::AppKit => macos_pattern(),
            HapticsTable::UiKit => ios_pattern(CoreHapticsEngine::Running),
            HapticsTable::Android => android_pattern(pattern, &Self::vibrator()).1,
            HapticsTable::Web => web_pattern(pattern, WebVibration::Available)
                .map_or(NO_ACTUATOR, |(_, outcome)| outcome),
        }
    }

    fn capabilities(&self, _source: Option<DeviceId>) -> HapticCapabilities {
        if self.fault == Some(Fault::OverclaimedPatterns) {
            return HapticCapabilities::FULL;
        }
        match self.table {
            HapticsTable::Win32 { pen } => windows_capabilities(Self::pen(pen).as_ref()),
            HapticsTable::AppKit => HapticCapabilities::FEEDBACK_ONLY,
            HapticsTable::UiKit => HapticCapabilities::FULL,
            HapticsTable::Android => {
                HapticCapabilities::new(true, PatternPlayback::Approximated, true, false)
            }
            HapticsTable::Web => {
                HapticCapabilities::new(true, PatternPlayback::Approximated, false, false)
            }
        }
    }
}

/// One reading of the shared decoder: a pointer reading, or a scroll, which
/// each backend assembles itself around the shared phase grammar.
#[derive(Debug, Clone, Copy)]
enum Reading {
    Pointer(NativeReading),
    /// A key decoded by the backend's shared table, with the Shift the OS
    /// reported, pressed then released.
    Key {
        key: NamedKey,
        shift: bool,
    },
    /// A key the window's input method composes through, as WebKit reports
    /// it after `compositionend`: the event says nothing composes and
    /// carries the key's own code.
    ComposingKey {
        key: NamedKey,
    },
    /// A composition step, as the backend's input method path sends it.
    Composition(CompositionStep),
    Scroll {
        reading: ScrollReading,
        time: ReadingTime,
        delta: (f64, f64),
    },
}

/// The pure decoders a backend shares, on its profile.
struct SharedAssembly {
    profile: Profile,
    fault: Option<Fault>,
    contacts: ContactRegistry,
    scrolling: ScrollPhases,
    ime: ImeDriver,
}

impl SharedAssembly {
    fn new(profile: Profile) -> Self {
        Self {
            profile,
            fault: None,
            contacts: ContactRegistry::new(native_clock(profile.clock)),
            scrolling: ScrollPhases::default(),
            ime: ImeDriver::new(profile.ime, None),
        }
    }

    fn broken(profile: Profile, fault: Fault) -> Self {
        Self {
            fault: Some(fault),
            ime: ImeDriver::new(profile.ime, Some(fault)),
            ..Self::new(profile)
        }
    }

    fn faulty(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    fn time(&self, stamp: Stamp) -> ReadingTime {
        let uptime = if self.faulty(Fault::SkewedClock) {
            stamp.uptime * 2
        } else {
            stamp.uptime
        };
        let nanos = u64::try_from(uptime.as_nanos()).expect("uptime fits");
        let time = match self.profile.clock {
            ClockShape::TickAndCounter => {
                let observed_ms = nanos / 1_000_000;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "the tick is the low 32 bits of the uptime"
                )]
                let tick = observed_ms as u32;
                let observed_ms = if self.faulty(Fault::TickOnly) {
                    u64::from(tick)
                } else {
                    observed_ms
                };
                let with_counter = stamp.counter && !self.faulty(Fault::CoarseOnly);
                ReadingTime {
                    coarse: NativeTime::TickMillis { tick, observed_ms },
                    counter: with_counter.then_some(QpcTicks(nanos / (1_000_000_000 / QPC_HZ))),
                }
            }
            ClockShape::UptimeSeconds => {
                ReadingTime::coarse(NativeTime::UptimeSeconds(uptime.as_secs_f64()))
            }
            ClockShape::Epoch => {
                ReadingTime::epoch(EventTime::from_nanos(EPOCH.as_nanos() + nanos))
            }
            ClockShape::Tick => {
                // The Wayland dispatch's own rule: the stamp read against the
                // monotonic clock on arrival.
                let observed_ms = nanos / 1_000_000;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "the stamp is the low 32 bits of the uptime"
                )]
                let tick = observed_ms as u32;
                let observed_ms = if self.faulty(Fault::TickOnly) {
                    u64::from(tick)
                } else {
                    observed_ms
                };
                WireTime::stamped(
                    tick,
                    observed_ms,
                    EventTime::from_nanos(EPOCH.as_nanos() + nanos),
                )
                .reading_time()
            }
        };
        if self.faulty(Fault::StampEachReading) {
            let clock = self.contacts.clock();
            let choice = if clock.supports(time, ClockChoice::Counter) {
                ClockChoice::Counter
            } else {
                ClockChoice::Coarse
            };
            return ReadingTime::epoch(clock.stamp(time, choice).expect("finite"));
        }
        time
    }

    fn contact_reading(&self, step: ContactStep, finite: bool) -> Option<NativeReading> {
        // A backend whose OS names no device has no reading from a named one.
        if !self.profile.kinds.contains(&step.kind)
            || (step.device.is_some() && !self.profile.names_devices)
        {
            return None;
        }
        let action = match step.action {
            ContactAction::Press => ReadingAction::Press(PointerButton::PRIMARY),
            ContactAction::Move => ReadingAction::Move,
            ContactAction::Release => ReadingAction::Release(PointerButton::PRIMARY),
            ContactAction::Cancel => ReadingAction::Cancel(NativeCancel::Platform),
            _ => return None,
        };
        let label = if self.faulty(Fault::OneLabel) {
            0
        } else {
            u64::from(step.contact)
        };
        let (x, y) = if finite {
            (step.x, step.y)
        } else if self.faulty(Fault::LenientDecode) {
            (0.0, 0.0)
        } else {
            (f64::NAN, step.y)
        };
        let mut reading =
            NativeReading::new(NativeContact(label), step.kind, action, self.time(step.at))
                .at_device(x, y, DevicePixelRatio::ONE);
        if let Some(device) = step.device
            && self.profile.names_devices
            && !self.faulty(Fault::NoDevice)
        {
            reading = reading.from_device(NativeDevice(u64::from(device)));
        }
        Some(reading)
    }

    fn capabilities(&self) -> InputCapabilities {
        let mut builder = InputCapabilities::builder()
            .pen(self.profile.capabilities.pen())
            .precise_scroll(self.profile.capabilities.precise_scroll())
            .trackpad_gestures(self.profile.capabilities.trackpad_gestures())
            .touchpad_hold(self.profile.capabilities.touchpad_hold())
            .touchpad_swipe(self.profile.capabilities.touchpad_swipe())
            .system_gesture_exclusion(
                self.profile
                    .capabilities
                    .input_region(InputRegionKind::SystemGestureExclusion),
            )
            .window_move(
                self.profile
                    .capabilities
                    .input_region(InputRegionKind::WindowMove),
            )
            .window_resize(
                self.profile
                    .capabilities
                    .input_region(InputRegionKind::WindowResize(ResizeEdge::Top)),
            )
            .caption_buttons(
                self.profile
                    .capabilities
                    .input_region(InputRegionKind::CaptionButton(CaptionButton::Close)),
            )
            .outgoing_drag(self.profile.capabilities.outgoing_drag());
        if self.faulty(Fault::UnderclaimedPen) {
            builder = builder.pen(Availability::Unavailable);
        }
        if self.faulty(Fault::OverclaimedScroll) {
            builder = builder.precise_scroll(Availability::Native);
        }
        if self.faulty(Fault::UnderclaimedGestures) {
            builder = builder.trackpad_gestures(Availability::Unavailable);
        }
        if self.faulty(Fault::OverclaimedDrag) {
            builder = builder.outgoing_drag(Availability::Native);
        }
        builder.build()
    }

    fn step_reading(&mut self, step: Step) -> Option<Reading> {
        let claimed = self.profile.capabilities;
        match step {
            Step::Contact(step) => self.contact_reading(step, true).map(Reading::Pointer),
            Step::Undecodable(step) => self.contact_reading(step, false).map(Reading::Pointer),
            Step::Pan(step) => {
                (claimed.precise_scroll() != Availability::Unavailable).then(|| self.pan(step))
            }
            Step::Pinch(step) => (claimed.trackpad_gestures() != Availability::Unavailable)
                .then(|| Reading::Pointer(self.pinch(step))),
            Step::Key(step) => self.key_reading(step),
            Step::ComposingKey(step) => (matches!(
                self.profile.keys,
                Some(KeyDecoder::Web | KeyDecoder::Android)
            ) && step.key == StepKey::Escape)
                .then_some(Reading::ComposingKey {
                    key: NamedKey::Escape,
                }),
            Step::Composition(step) => self.ime.reading(step).map(Reading::Composition),
            _ => None,
        }
    }

    /// The key the backend's table decodes `step` to: Win32's virtual-key
    /// codes (`VK_APPS` 0x5D, `VK_F10` 0x79), AppKit's key codes.
    fn key_reading(&self, step: KeyStep) -> Option<Reading> {
        let decoder = self.profile.keys?;
        let key = match (decoder, step.key) {
            (KeyDecoder::Win32, StepKey::Menu) => vk_to_key(0x5D, step.shift),
            (KeyDecoder::Win32, StepKey::F10) => vk_to_key(0x79, step.shift),
            (KeyDecoder::Xkb, StepKey::Menu) => key_of(xkb_keysym::MENU, ""),
            (KeyDecoder::Xkb, StepKey::F10) => key_of(xkb_keysym::F10, ""),
            (KeyDecoder::AppKit, StepKey::Menu) => keycode_to_key(kvk::PC_MENU)?,
            (KeyDecoder::AppKit, StepKey::F10) => keycode_to_key(kvk::F10)?,
            _ => return None,
        };
        let key = match key {
            Key::Named(named)
                if !(self.faulty(Fault::MenuKeyUnidentified) && step.key == StepKey::Menu) =>
            {
                named
            }
            _ => NamedKey::Unidentified,
        };
        Some(Reading::Key {
            key,
            shift: step.shift,
        })
    }

    fn pan(&self, step: PanStep) -> Reading {
        let phase = gesture_phase(step.phase);
        let reading = if step.momentum {
            ScrollReading::momentum(phase)
        } else {
            ScrollReading::fingers(phase, true)
        };
        Reading::Scroll {
            reading,
            time: self.time(step.at),
            delta: (step.dx, step.dy),
        }
    }

    fn pinch(&self, step: PinchStep) -> NativeReading {
        let (component, delta) = match step.change {
            PinchChange::Rotation(radians) => {
                (GestureComponent::Rotation, GestureDelta::Rotation(radians))
            }
            PinchChange::Scale(factor) => (GestureComponent::Scale, GestureDelta::Scale(factor)),
            _ => (GestureComponent::Scale, GestureDelta::None),
        };
        let phase = gesture_phase(step.phase);
        let reading = NativeReading::new(
            GESTURE,
            PointerKind::Trackpad,
            ReadingAction::Gesture(GestureReading {
                component,
                phase,
                delta,
                with_next: false,
            }),
            self.time(step.at),
        )
        .with_primary(true);
        if self.faulty(Fault::FrozenFocal) && phase != GesturePhase::Began {
            reading
        } else {
            reading.at_device(step.x, step.y, DevicePixelRatio::ONE)
        }
    }

    fn decode_reading(&mut self, reading: Reading) -> Vec<PlatformInput> {
        match reading {
            Reading::Composition(step) => {
                self.ime.apply(step);
                Vec::new()
            }
            Reading::Key { key, shift } => {
                let modifiers = if shift {
                    Modifiers::SHIFT
                } else {
                    Modifiers::NONE
                };
                [KeyState::Down(KeyPress::First), KeyState::Up]
                    .into_iter()
                    .map(|state| {
                        PlatformInput::Keyboard(
                            KeyEvent::new(state, Key::Named(key), Code::Unidentified, EPOCH)
                                .with_modifiers(modifiers),
                        )
                    })
                    .collect()
            }
            Reading::ComposingKey { key } => {
                const ESCAPE_KEY_CODE: u32 = 27;
                // The host composes; the key event itself says nothing does
                // (WebKit after `compositionend`, and every Android key).
                let host_composing = !self.faulty(Fault::ComposingKeyFromEventOnly);
                let composing = if self.profile.keys == Some(KeyDecoder::Android) {
                    android_keys::key_composition(host_composing)
                } else {
                    key_composition(false, ESCAPE_KEY_CODE, host_composing)
                };
                [KeyState::Down(KeyPress::First), KeyState::Up]
                    .into_iter()
                    .map(|state| {
                        PlatformInput::Keyboard(
                            KeyEvent::new(state, Key::Named(key), Code::Unidentified, EPOCH)
                                .with_composition(composing),
                        )
                    })
                    .collect()
            }
            Reading::Pointer(reading) => {
                if self.faulty(Fault::DropRelease)
                    && matches!(reading.action, ReadingAction::Release(_))
                {
                    return Vec::new();
                }
                let mut inputs = decode(&mut self.contacts, &reading)
                    .unwrap_or_else(DecodeError::into_inputs)
                    .into_vec();
                if self.faulty(Fault::ClaimedCancel) {
                    for input in &mut inputs {
                        if let PlatformInput::Pointer(PointerEvent::Cancel(cancel)) = input {
                            cancel.reason = CancelReason::Claimed;
                        }
                    }
                }
                if self.faulty(Fault::Unfloored) {
                    let raw = self
                        .contacts
                        .clock()
                        .stamp(reading.time, ClockChoice::Coarse)
                        .expect("finite");
                    for input in &mut inputs {
                        if let PlatformInput::Pointer(PointerEvent::Up(up)) = input {
                            up.sample.time = raw;
                        }
                    }
                }
                inputs
            }
            Reading::Scroll {
                reading,
                time,
                delta,
            } => {
                let time = self.contacts.stamp(time).expect("finite");
                let pointer =
                    PointerSource::new(PointerId::new(NonZeroU64::MIN), PointerKind::Trackpad)
                        .with_role(PointerRole::Primary);
                let position = PointerPosition::try_new(Point::new(10.0, 20.0)).expect("finite");
                let delta =
                    ScrollDelta::try_new(ScrollUnit::Pixels, delta.0, delta.1).expect("finite");
                let mut scroll = ScrollEvent::new(pointer, time, position, delta)
                    .with_precision(ScrollPrecision::Precise);
                let phase = self
                    .scrolling
                    .phase(NativeSurface::default(), None, reading)
                    .filter(|_| !self.faulty(Fault::UnphasedPan));
                if let Some(phase) = phase {
                    scroll = scroll.with_phase(phase);
                }
                vec![PlatformInput::Pointer(PointerEvent::Scroll(scroll))]
            }
        }
    }

    fn restart(&mut self) {
        self.contacts = ContactRegistry::new(native_clock(self.profile.clock));
        self.scrolling = ScrollPhases::default();
        self.ime.restart();
    }
}

fn native_clock(shape: ClockShape) -> NativeClock {
    match shape {
        ClockShape::TickAndCounter => NativeClock::new(
            EPOCH,
            Duration::ZERO,
            Some(CounterAnchor {
                count: QpcTicks(0),
                frequency: NonZeroU64::new(QPC_HZ).expect("nonzero"),
            }),
        ),
        ClockShape::UptimeSeconds | ClockShape::Tick => {
            NativeClock::new(EPOCH, Duration::ZERO, None)
        }
        ClockShape::Epoch => NativeClock::epoch_only(),
    }
}

const fn gesture_phase(phase: StepPhase) -> GesturePhase {
    match phase {
        StepPhase::Began => GesturePhase::Began,
        StepPhase::Changed => GesturePhase::Changed,
        StepPhase::Ended => GesturePhase::Ended,
        _ => GesturePhase::Cancelled,
    }
}

impl BackendUnderTest for SharedAssembly {
    type Reading = Reading;

    fn capabilities(&self) -> InputCapabilities {
        SharedAssembly::capabilities(self)
    }

    fn clock(&self) -> ClockProfile {
        match self.profile.clock {
            ClockShape::TickAndCounter => ClockProfile::coarse(Duration::from_millis(1))
                .with_counter(Duration::from_nanos(1_000_000_000 / QPC_HZ))
                .wrapping_after(Duration::from_millis(1 << 32)),
            ClockShape::UptimeSeconds => ClockProfile::coarse(Duration::from_micros(1)),
            ClockShape::Epoch => ClockProfile::coarse(Duration::from_nanos(1)),
            ClockShape::Tick => ClockProfile::coarse(Duration::from_millis(1))
                .wrapping_after(Duration::from_millis(1 << 32)),
        }
    }

    fn restart(&mut self) {
        SharedAssembly::restart(self);
    }

    fn reading(&mut self, step: Step) -> Option<Reading> {
        self.step_reading(step)
    }

    fn decode(&mut self, reading: Reading) -> impl Iterator<Item = HostInput> + use<'_> {
        self.decode_reading(reading)
            .into_iter()
            .map(HostInput::Platform)
    }

    fn haptics(&mut self) -> Option<Rc<dyn PlatformHaptics>> {
        let table = self.profile.haptics?;
        Some(Rc::new(TableHaptics {
            table,
            fault: self.fault,
        }))
    }

    fn drag_source(&mut self) -> Option<Rc<dyn PlatformDragSource>> {
        let declared = self.profile.drag?;
        let timing = if self.faulty(Fault::WrongDragTiming) {
            match declared {
                OsDragStart::OnLeavingWindow => OsDragStart::AtStart { eager_data: false },
                OsDragStart::AtStart { .. } => OsDragStart::OnLeavingWindow,
            }
        } else {
            declared
        };
        Some(Rc::new(ProfileDragSource(timing)))
    }

    fn drag_start(&self) -> OsDragStart {
        self.profile.drag.unwrap_or(OsDragStart::OnLeavingWindow)
    }

    fn focus_text_store(&mut self, store: Rc<dyn TextStore>) -> TextInputPath {
        self.ime.focus(store)
    }

    fn replay_recording(&mut self, session: &[Recorded]) -> RecordingReplay {
        journal_and_replay(self.profile.journal, self.fault, session)
    }
}

/// A drag source that only declares when it starts: the decoders have no OS behind them.
struct ProfileDragSource(OsDragStart);

impl PlatformDragSource for ProfileDragSource {
    fn start_timing(&self) -> OsDragStart {
        self.0
    }

    fn start(&self, _request: OsDragRequest) -> Result<(), DragError> {
        Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into())
    }
}

/// The headless backend: the shared decoder's output delivered through a
/// headless window's handler, whose first input is the window's
/// capability snapshot.
struct Headless {
    assembly: SharedAssembly,
    _owner: OwnerPlatform,
    window: Rc<dyn HostWindow>,
    handler: std::rc::Rc<flui_testing::window_handler::RecordingWindowHandler>,
    capabilities: InputCapabilities,
}

impl Headless {
    fn new() -> Self {
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let installed = std::rc::Rc::clone(&saved);
        Box::new(HeadlessPlatform::new().with_os_drag(input_availability::DESKTOP_DRAG_START))
            .run(crate::app::on_ready(move |owner| {
                *installed.borrow_mut() = Some(owner);
                Ok(())
            }))
            .expect("headless owner");
        let owner: OwnerPlatform = saved.borrow_mut().take().expect("started owner");
        let handler = flui_testing::window_handler::RecordingWindowHandler::new();
        let window = owner
            .open_window(WindowOptions::default(), handler.clone())
            .expect("open")
            .try_ready()
            .expect("ready");
        let capabilities = handler
            .inputs()
            .into_iter()
            .find_map(|input| match input {
                PlatformInput::Capabilities(capabilities) => Some(capabilities),
                _ => None,
            })
            .expect("the snapshot is the handler's first input");
        handler.take_calls();
        let profile = Profile {
            clock: ClockShape::Epoch,
            kinds: ALL_KINDS,
            names_devices: true,
            capabilities,
            // Unused: the headless rows play on the window's own actuator.
            haptics: Some(HapticsTable::Win32 { pen: false }),
            drag: None,
            keys: None,
            ime: Ime::None("the headless backend has no input method"),
            journal: Backend::Headless,
        };
        Self {
            assembly: SharedAssembly::new(profile),
            _owner: owner,
            window,
            handler,
            capabilities,
        }
    }

    fn mock(&self) -> &HeadlessHostWindow {
        (&*self.window as &dyn std::any::Any)
            .downcast_ref::<HeadlessHostWindow>()
            .expect("headless window")
    }
}

impl BackendUnderTest for Headless {
    type Reading = Reading;

    fn capabilities(&self) -> InputCapabilities {
        self.capabilities
    }

    fn clock(&self) -> ClockProfile {
        ClockProfile::coarse(Duration::from_nanos(1))
    }

    fn restart(&mut self) {
        self.assembly.restart();
        self.handler.take_calls();
    }

    fn reading(&mut self, step: Step) -> Option<Reading> {
        self.assembly.step_reading(step)
    }

    fn decode(&mut self, reading: Reading) -> impl Iterator<Item = HostInput> + use<'_> {
        for input in self.assembly.decode_reading(reading) {
            self.mock().inject_event(input);
        }
        self.handler
            .take_calls()
            .into_iter()
            .filter_map(|call| match call {
                flui_testing::window_handler::HandlerCall::Input(input) => {
                    Some(HostInput::Platform(input))
                }
                _ => None,
            })
    }

    fn haptics(&mut self) -> Option<Rc<dyn PlatformHaptics>> {
        self.window.haptics()
    }

    fn drag_source(&mut self) -> Option<Rc<dyn PlatformDragSource>> {
        self.window.drag_source()
    }

    fn drag_start(&self) -> OsDragStart {
        input_availability::DESKTOP_DRAG_START
    }

    fn focus_text_store(&mut self, store: Rc<dyn TextStore>) -> TextInputPath {
        self.assembly.focus_text_store(store)
    }

    fn replay_recording(&mut self, session: &[Recorded]) -> RecordingReplay {
        self.assembly.replay_recording(session)
    }
}

/// The native Win32 backend on this host: a real window's capability
/// snapshot, its OLE drag source and its haptic actuator, with the shared
/// decoder standing in for the `WM_POINTER` translation in front of it.
#[cfg(target_os = "windows")]
struct Win32Window {
    assembly: SharedAssembly,
    // Field order: the window closes before its platform goes.
    window: Rc<dyn HostWindow>,
    _platform: flui_native::WindowsPlatform,
    capabilities: InputCapabilities,
}

#[cfg(target_os = "windows")]
impl Win32Window {
    fn new() -> Self {
        let platform = flui_native::WindowsPlatform::try_new().expect("native Windows platform");
        let handler = flui_testing::window_handler::RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), handler.clone())
            .expect("a Win32 window");
        let capabilities = handler
            .inputs()
            .into_iter()
            .find_map(|input| match input {
                PlatformInput::Capabilities(capabilities) => Some(capabilities),
                _ => None,
            })
            .expect("the snapshot is the handler's first input");
        Self {
            assembly: SharedAssembly::new(Profile {
                capabilities,
                ..win32()
            }),
            window,
            _platform: platform,
            capabilities,
        }
    }
}

#[cfg(target_os = "windows")]
impl BackendUnderTest for Win32Window {
    type Reading = Reading;

    fn capabilities(&self) -> InputCapabilities {
        self.capabilities
    }

    fn clock(&self) -> ClockProfile {
        BackendUnderTest::clock(&self.assembly)
    }

    fn restart(&mut self) {
        self.assembly.restart();
    }

    fn reading(&mut self, step: Step) -> Option<Reading> {
        self.assembly.step_reading(step)
    }

    fn decode(&mut self, reading: Reading) -> impl Iterator<Item = HostInput> + use<'_> {
        self.assembly
            .decode_reading(reading)
            .into_iter()
            .map(HostInput::Platform)
    }

    fn haptics(&mut self) -> Option<Rc<dyn PlatformHaptics>> {
        self.window.haptics()
    }

    fn drag_source(&mut self) -> Option<Rc<dyn PlatformDragSource>> {
        self.window.drag_source()
    }

    fn drag_start(&self) -> OsDragStart {
        input_availability::DESKTOP_DRAG_START
    }

    fn focus_text_store(&mut self, store: Rc<dyn TextStore>) -> TextInputPath {
        self.assembly.focus_text_store(store)
    }

    fn replay_recording(&mut self, _session: &[Recorded]) -> RecordingReplay {
        RecordingReplay::NotDriven(REAL_WINDOW_NOT_DRIVEN)
    }
}

/// Why the recording rows are not driven through a real window: the input method events,
/// notices, preferences and displays it would deliver are what its OS reports, which a test
/// cannot script; the decoders' rows drive the same delivery code with each backend's journal.
#[cfg(target_os = "windows")]
const REAL_WINDOW_NOT_DRIVEN: &str = "a real window delivers what its OS reports, which a test \
     cannot script; the backend's decoder rows drive the same journaled delivery code";

/// The recording rows, each of which a real window fails as not driven.
const RECORDING_ROWS: [&str; 4] = [
    "a_recorded_composition_replays_as_it_was_delivered",
    "a_recorded_lifecycle_replays_as_it_was_reported",
    "recorded_preference_reads_replay_as_they_were_answered",
    "recorded_display_reads_replay_as_they_were_answered",
];

/// Deliver `session` through the journaled delivery code as `backend` does, broken by `fault`,
/// and replay what it journaled on the headless host.
fn journal_and_replay(
    backend: Backend,
    fault: Option<Fault>,
    session: &[Recorded],
) -> RecordingReplay {
    #[cfg(debug_assertions)]
    {
        recordings::journal_and_replay(backend, fault, session)
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (backend, fault, session);
        RecordingReplay::NotDriven("a build without debug assertions compiles no native journal")
    }
}

/// What the native X11 host's decoder reads: the server's device list, or
/// one XInput 2 event, or a key by its keysym.
#[derive(Debug, Clone)]
enum X11Reading {
    Devices(Vec<x11::DeviceDescription>),
    Event(x11::XiEvent),
    Key {
        keysym: u32,
        shift: bool,
    },
    /// The window lost the focus (a core `FocusOut`).
    FocusOut(EventTime),
    /// A composition step of the window's input context.
    Composition(CompositionStep),
}

/// The native X11 host's decoder (`input::linux::x11::decode`): each step as
/// the XInput 2 events the server sends for it, with the devices it lists,
/// and the keys through the XKB keysym table. Touch and pen are XInput 2's;
/// a press of a device the server has not listed yet follows the hierarchy
/// change that lists it. The real window runs the table from XTest in the
/// `x11_window` harness (`the_x11_window_input_conforms`), which names the
/// rows only this decoder holds.
struct X11Decoder {
    pointers: x11::X11Pointers,
    devices: Vec<x11::DeviceDescription>,
    /// The pinch's scale since it began, which XInput 2.4 reports.
    pinch_scale: f64,
    /// The window's input context: IBus, Fcitx5 or XIM, translated into
    /// `zwp_text_input_v3`'s events.
    ime: ImeDriver,
}

impl X11Decoder {
    const MASTER: u16 = 2;
    const XTEST: u16 = 4;
    const SCREEN: u16 = 10;
    const STYLUS: u16 = 11;

    fn new() -> Self {
        let mut decoder = Self {
            pointers: x11::X11Pointers::new(Self::clock()),
            devices: Vec::new(),
            pinch_scale: 1.0,
            ime: ImeDriver::new(Ime::TextInputV3, None),
        };
        decoder.restart();
        decoder
    }

    fn device(id: u16, name: &str, direct_touch: bool) -> x11::DeviceDescription {
        x11::DeviceDescription {
            id,
            master: false,
            pointer: true,
            name: name.to_owned(),
            direct_touch,
            axes: Vec::new(),
            scrolls: Vec::new(),
        }
    }

    fn restart(&mut self) {
        self.pointers = x11::X11Pointers::new(Self::clock());
        self.ime.restart();
        self.devices = vec![
            x11::DeviceDescription {
                master: true,
                pointer: false,
                ..Self::device(Self::MASTER, "Virtual core pointer", false)
            },
            Self::device(Self::XTEST, "Virtual core XTEST pointer", false),
            Self::device(Self::SCREEN, "Touchscreen", true),
            Self::device(Self::STYLUS, "Pen stylus", false),
        ];
        let _ = self.pointers.devices(&self.devices, EPOCH);
    }

    /// The monotonic clock the server's time keeps, anchored at the epoch.
    fn clock() -> NativeClock {
        NativeClock::new(EPOCH, Duration::ZERO, None)
    }

    fn time(stamp: Stamp) -> EventTime {
        let nanos = u64::try_from(stamp.uptime.as_nanos()).expect("uptime fits");
        EventTime::from_nanos(EPOCH.as_nanos() + nanos)
    }

    /// A step's time as the server stamps it: milliseconds of the
    /// monotonic clock, read as the event arrives.
    fn xi_time(stamp: Stamp) -> x11::XiTime {
        let observed_ms = u64::try_from(stamp.uptime.as_millis()).expect("uptime fits");
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the server's time is the low 32 bits of the clock"
        )]
        let server_ms = observed_ms as u32;
        x11::XiTime {
            server_ms,
            observed_ms,
            arrival: Self::time(stamp),
        }
    }

    /// A pinch step as XInput 2.4 reports it: a begin, the scale since it
    /// began, the rotation since the last update in clockwise degrees, an
    /// end.
    fn pinch(&mut self, step: PinchStep) -> Vec<X11Reading> {
        let (factor, degrees) = match step.change {
            PinchChange::Scale(factor) => (factor, 0.0),
            PinchChange::Rotation(radians) => (1.0, radians.to_degrees()),
            _ => (1.0, 0.0),
        };
        let mut actions = Vec::new();
        match step.phase {
            StepPhase::Began => {
                self.pinch_scale = 1.0;
                actions.push(x11::XiAction::PinchBegin);
                if factor != 1.0 || degrees != 0.0 {
                    self.pinch_scale *= factor;
                    actions.push(x11::XiAction::PinchUpdate {
                        scale: self.pinch_scale,
                        rotation: degrees,
                    });
                }
            }
            StepPhase::Changed => {
                self.pinch_scale *= factor;
                actions.push(x11::XiAction::PinchUpdate {
                    scale: self.pinch_scale,
                    rotation: degrees,
                });
            }
            StepPhase::Ended => actions.push(x11::XiAction::PinchEnd { cancelled: false }),
            _ => actions.push(x11::XiAction::PinchEnd { cancelled: true }),
        }
        actions
            .into_iter()
            .map(|action| {
                X11Reading::Event(x11::XiEvent {
                    action,
                    master: x11::XiMaster(Self::MASTER),
                    source: x11::XiSlave(Self::XTEST),
                    detail: 2,
                    position: (step.x, step.y),
                    emulated: false,
                    modifiers: 0,
                    valuators: Vec::new(),
                    time: Self::xi_time(step.at),
                })
            })
            .collect()
    }

    fn contact(&mut self, step: ContactStep, finite: bool) -> Option<Vec<X11Reading>> {
        let mut readings = Vec::new();
        let (named, source, touch) = match step.kind {
            PointerKind::Touch => (step.device, Self::SCREEN, true),
            PointerKind::Pen { .. } => (step.device, Self::STYLUS, false),
            PointerKind::Mouse if step.device.is_none() => (None, Self::XTEST, false),
            _ => return None,
        };
        let source = match named {
            // A device of its own: the server lists it first.
            Some(device) => {
                let id = 50 + u16::try_from(device).expect("a small device number");
                if !self.devices.iter().any(|known| known.id == id) {
                    let name = if touch { "Touchscreen" } else { "Pen stylus" };
                    self.devices.push(Self::device(id, name, touch));
                    readings.push(X11Reading::Devices(self.devices.clone()));
                }
                id
            }
            None => source,
        };
        let action = match (step.action, touch) {
            (ContactAction::Press, true) => x11::XiAction::TouchBegin,
            (ContactAction::Move, true) => x11::XiAction::TouchUpdate,
            (ContactAction::Release, true) => x11::XiAction::TouchEnd,
            (ContactAction::Press, false) => x11::XiAction::ButtonPress,
            (ContactAction::Move, false) => x11::XiAction::Motion,
            (ContactAction::Release, false) => x11::XiAction::ButtonRelease,
            // A grab takes the pointer mid-press.
            (ContactAction::Cancel, false) => x11::XiAction::Leave { grabbed: true },
            // A touch ends early only with the window's focus.
            (ContactAction::Cancel, true) => {
                readings.push(X11Reading::FocusOut(Self::time(step.at)));
                return Some(readings);
            }
            _ => return None,
        };
        let detail = if touch { step.contact } else { 1 };
        readings.push(X11Reading::Event(x11::XiEvent {
            action,
            master: x11::XiMaster(Self::MASTER),
            source: x11::XiSlave(source),
            detail,
            position: if finite {
                (step.x, step.y)
            } else {
                (f64::NAN, step.y)
            },
            emulated: false,
            modifiers: 0,
            valuators: Vec::new(),
            time: Self::xi_time(step.at),
        }));
        Some(readings)
    }
}

impl BackendUnderTest for X11Decoder {
    type Reading = Vec<X11Reading>;

    fn capabilities(&self) -> InputCapabilities {
        input_availability::x11(true)
    }

    /// The native X11 window starts its sessions over XDND when the pointer
    /// leaves it; `drag::linux::x11`'s tests run real sessions on an X server.
    fn drag_source(&mut self) -> Option<Rc<dyn PlatformDragSource>> {
        Some(Rc::new(ProfileDragSource(
            input_availability::DESKTOP_DRAG_START,
        )))
    }

    fn drag_start(&self) -> OsDragStart {
        input_availability::DESKTOP_DRAG_START
    }

    fn focus_text_store(&mut self, store: Rc<dyn TextStore>) -> TextInputPath {
        self.ime.focus(store)
    }

    fn replay_recording(&mut self, session: &[Recorded]) -> RecordingReplay {
        journal_and_replay(Backend::X11, None, session)
    }

    fn clock(&self) -> ClockProfile {
        ClockProfile::coarse(Duration::from_millis(1))
            .wrapping_after(Duration::from_millis(1 << 32))
    }

    fn restart(&mut self) {
        X11Decoder::restart(self);
    }

    fn reading(&mut self, step: Step) -> Option<Vec<X11Reading>> {
        match step {
            Step::Pinch(step) => Some(self.pinch(step)),
            Step::Contact(step) => self.contact(step, true),
            Step::Undecodable(step) => self.contact(step, false),
            Step::Composition(step) => self
                .ime
                .reading(step)
                .map(|step| vec![X11Reading::Composition(step)]),
            Step::Key(step) => {
                // `keysymdef.h`: Menu, F10.
                let keysym = match step.key {
                    StepKey::Menu => 0xff67,
                    StepKey::F10 => 0xffc7,
                    _ => return None,
                };
                Some(vec![X11Reading::Key {
                    keysym,
                    shift: step.shift,
                }])
            }
            _ => None,
        }
    }

    fn decode(&mut self, readings: Vec<X11Reading>) -> impl Iterator<Item = HostInput> + use<'_> {
        let mut inputs = Vec::new();
        for reading in readings {
            match reading {
                X11Reading::Devices(devices) => inputs.extend(
                    self.pointers
                        .devices(&devices, EPOCH)
                        .into_iter()
                        .map(|(_, input)| input),
                ),
                X11Reading::Event(event) => {
                    inputs.extend(
                        self.pointers
                            .event(NativeSurface(1), DevicePixelRatio::ONE, &event)
                            .inputs,
                    );
                }
                X11Reading::Composition(step) => self.ime.apply(step),
                X11Reading::FocusOut(time) => inputs.extend(self.pointers.cancel_surface(
                    NativeSurface(1),
                    NativeCancel::FocusLost,
                    time,
                )),
                X11Reading::Key { keysym, shift } => {
                    let modifiers = if shift {
                        Modifiers::SHIFT
                    } else {
                        Modifiers::NONE
                    };
                    let key = x11_keys::key_of(keysym, "");
                    inputs.extend(
                        [KeyState::Down(KeyPress::First), KeyState::Up].map(|state| {
                            PlatformInput::Keyboard(
                                KeyEvent::new(state, key.clone(), Code::Unidentified, EPOCH)
                                    .with_modifiers(modifiers),
                            )
                        }),
                    );
                }
            }
        }
        inputs.into_iter().map(HostInput::Platform)
    }
}

fn x11_decoder_conforms() {
    assert_backend_conforms(&mut X11Decoder::new());
}

fn headless_conforms() {
    assert_backend_conforms(&mut Headless::new());
}

/// The real Win32 window holds every row but the recording rows, which it fails as not
/// driven (`REAL_WINDOW_NOT_DRIVEN`).
#[cfg(target_os = "windows")]
fn win32_window_conforms() {
    use flui_testing::backend_conformance::FailureKind;

    let report = run_backend_conformance(&mut Win32Window::new());
    let mut wrong = Vec::new();
    for (row, _, outcome) in &report.rows {
        let expected_not_driven = RECORDING_ROWS.contains(row);
        let ok = match outcome {
            RowOutcome::Failed(failure) => {
                expected_not_driven && failure.kind == FailureKind::NotDriven
            }
            _ => !expected_not_driven,
        };
        if !ok {
            wrong.push(format!("{row}: {outcome:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "the Win32 window's rows:\n{}",
        wrong.join("\n")
    );
}

fn win32_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(win32()));
}

fn win32_pen_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(win32_pen()));
}

fn appkit_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(appkit()));
}

fn uikit_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(uikit()));
}

fn android_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(android()));
}

fn android_api_23_conforms() {
    assert_backend_conforms(&mut SharedAssembly::new(android_api_23()));
}

fn android_without_view_conforms() {
    assert_backend_conforms(&mut SharedAssembly::new(android_without_view()));
}

fn web_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(web()));
}

fn wayland_decoders_conform() {
    assert_backend_conforms(&mut SharedAssembly::new(wayland()));
}

/// The native Wayland backend on the compositor `WAYLAND_DISPLAY` names: a
/// real window's capability snapshot, which the compositor's globals decide,
/// with the shared decoder standing in for the seat translation in front of
/// it (`input::linux::wayland::wire`, tested beside it and against a Weston
/// seat by `wayland_input`). Skipped where no compositor answers, and failed
/// there when `FLUI_REQUIRE_WAYLAND` is set. Run by
/// `wayland_window::the_wayland_window_input_conforms`, in the Wayland suite
/// that has a compositor, not in this table, which runs where none is named.
#[cfg(all(target_os = "linux", feature = "wayland"))]
pub(crate) fn wayland_window_conforms() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        assert!(
            std::env::var_os("FLUI_REQUIRE_WAYLAND").is_none(),
            "FLUI_REQUIRE_WAYLAND is set and WAYLAND_DISPLAY names no compositor"
        );
        eprintln!("wayland window: skipped, WAYLAND_DISPLAY names no compositor");
        return;
    }
    let platform = flui_native::WaylandPlatform::try_new().expect("the compositor answers");
    let handler = flui_testing::window_handler::RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), handler.clone())
        .expect("a Wayland window");
    let capabilities = handler
        .inputs()
        .into_iter()
        .find_map(|input| match input {
            PlatformInput::Capabilities(capabilities) => Some(capabilities),
            _ => None,
        })
        .expect("the snapshot is the handler's first input");
    assert_eq!(
        capabilities.precise_scroll(),
        Availability::Native,
        "a Wayland window scrolls precisely"
    );
    assert_eq!(
        window.haptics().map(|haptics| haptics.capabilities(None)),
        Some(HapticCapabilities::NONE),
        "a desktop compositor has no actuator"
    );
    // A compositor without `tablet-v2` reports no pen.
    let kinds: &'static [PointerKind] = if capabilities.pen() == Availability::Unavailable {
        &[PointerKind::Touch, PointerKind::Mouse]
    } else {
        ALL_KINDS
    };
    assert_backend_conforms(&mut SharedAssembly::new(Profile {
        kinds,
        capabilities,
        ..wayland()
    }));
    flui_testing::window_commands::AdmitAndApply::close_for_cleanup(&*window);
}

fn uikit_os_drag_conforms() {
    assert_backend_conforms(&mut SharedAssembly::new(uikit_os_drag()));
}

/// UIKit once its native drag session lands, at lift. The web starts its HTML
/// drag at `dragstart`; Win32 its OLE session when the pointer leaves the window.
fn uikit_os_drag() -> Profile {
    with_os_drag(uikit(), input_availability::IOS_DRAG_START)
}

#[test]
fn every_backend_passes_the_conformance_table() {
    super::run_table(
        "backend conformance",
        &[
            ("headless", headless_conforms),
            ("win32", win32_decoders_conform),
            #[cfg(target_os = "windows")]
            ("win32 window", win32_window_conforms),
            ("win32_with_a_haptic_pen", win32_pen_decoders_conform),
            ("appkit", appkit_decoders_conform),
            ("uikit", uikit_decoders_conform),
            ("android", android_decoders_conform),
            ("android below API 24", android_api_23_conforms),
            ("android without FluiView", android_without_view_conforms),
            ("web", web_decoders_conform),
            ("wayland", wayland_decoders_conform),
            ("native x11", x11_decoder_conforms),
            ("uikit with OS drag", uikit_os_drag_conforms),
        ],
    );
}

/// The IME rows run on every input method path the table drives. A path the
/// table cannot drive reports its `docs/gaps.md` entry, never passed or not
/// applicable: closing the gap means driving the path here.
#[test]
fn each_input_method_path_holds_the_ime_rows_or_names_its_gap() {
    const ROWS: [&str; 3] = [
        "a_composition_reaches_the_field_in_order",
        "a_cancelled_composition_leaves_the_field_as_it_was",
        "each_composition_step_is_one_edit_of_the_field",
    ];
    let driven = if cfg!(all(
        target_os = "linux",
        any(feature = "wayland", feature = "x11")
    )) {
        RowOutcome::Held
    } else {
        RowOutcome::NotApplicable(NO_LINUX_HOST)
    };
    let backends: [(&str, Profile, RowOutcome); 7] = [
        ("win32", win32(), RowOutcome::Held),
        ("appkit", appkit(), RowOutcome::Held),
        ("uikit", uikit(), RowOutcome::Held),
        ("android", android(), RowOutcome::Held),
        ("web", web(), RowOutcome::Held),
        ("web through a textarea", web_textarea(), RowOutcome::Held),
        ("wayland", wayland(), driven.clone()),
    ];
    let mut wrong = Vec::new();
    for (name, profile, expected) in backends {
        let report = run_backend_conformance(&mut SharedAssembly::new(profile));
        for row in ROWS {
            let outcome = report.outcome(row);
            if outcome != Some(&expected) {
                wrong.push(format!("{name}: {row} is {outcome:?}, not {expected:?}"));
            }
        }
    }
    let report = run_backend_conformance(&mut X11Decoder::new());
    for row in ROWS {
        let outcome = report.outcome(row);
        if outcome != Some(&driven) {
            wrong.push(format!("native x11: {row} is {outcome:?}, not {driven:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every decoder's session of each kind goes through the journaled delivery code with a capture
/// of its backend, and what it journaled replays on the headless host: the recording rows hold
/// for each, the headless backend's own included, and none passes as not applicable.
#[test]
fn each_backend_s_recordings_replay_on_the_headless_host() {
    let reports = [
        ("headless", run_backend_conformance(&mut Headless::new())),
        (
            "native x11",
            run_backend_conformance(&mut X11Decoder::new()),
        ),
    ]
    .into_iter()
    .chain(
        [
            ("win32", win32()),
            ("appkit", appkit()),
            ("uikit", uikit()),
            ("android", android()),
            ("web", web()),
            ("wayland", wayland()),
        ]
        .map(|(name, profile)| {
            (
                name,
                run_backend_conformance(&mut SharedAssembly::new(profile)),
            )
        }),
    );
    let mut wrong = Vec::new();
    for (name, report) in reports {
        for row in RECORDING_ROWS {
            let outcome = report.outcome(row);
            if outcome != Some(&RowOutcome::Held) {
                wrong.push(format!("{name}: {row} is {outcome:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A row, the fault that breaks it and the backend profile it applies to.
type BrokenRow = (&'static str, Fault, fn() -> Profile);

const BROKEN: &[BrokenRow] = &[
    (
        "a_contact_is_one_pointer_from_down_to_up",
        Fault::DropRelease,
        win32,
    ),
    (
        "a_reused_touch_label_is_a_new_pointer",
        Fault::DropRelease,
        uikit,
    ),
    ("a_second_touch_is_additional", Fault::OneLabel, android),
    (
        "a_named_device_is_announced_before_its_first_contact",
        Fault::NoDevice,
        android,
    ),
    (
        "event_times_follow_the_reading_clock",
        Fault::SkewedClock,
        appkit,
    ),
    ("event_times_never_go_back", Fault::Unfloored, web),
    ("the_coarse_clock_wraps_forward", Fault::TickOnly, win32),
    // Wayland's stamp wraps too, read through its own rule.
    ("the_coarse_clock_wraps_forward", Fault::TickOnly, wayland),
    (
        "precise_readings_are_stamped_from_the_counter",
        Fault::CoarseOnly,
        win32,
    ),
    (
        "a_sequence_keeps_the_clock_it_started_on",
        Fault::StampEachReading,
        win32,
    ),
    (
        "a_device_whose_reading_lacked_the_counter_stays_coarse",
        Fault::StampEachReading,
        win32,
    ),
    (
        "two_finger_pan_is_phased_scroll_on_every_backend",
        Fault::UnphasedPan,
        appkit,
    ),
    (
        "pan_zoom_carries_only_scale_and_rotation",
        Fault::FrozenFocal,
        appkit,
    ),
    (
        "an_undecodable_reading_cancels_its_contact_as_invalid_input",
        Fault::LenientDecode,
        uikit,
    ),
    ("pen_is_delivered_as_claimed", Fault::UnderclaimedPen, win32),
    (
        "precise_scroll_is_delivered_as_claimed",
        Fault::OverclaimedScroll,
        web,
    ),
    (
        "trackpad_gestures_are_delivered_as_claimed",
        Fault::UnderclaimedGestures,
        appkit,
    ),
    (
        "no_backend_cancels_a_contact_as_claimed",
        Fault::ClaimedCancel,
        android,
    ),
    ("a_backend_never_queues", Fault::QueuingActuator, uikit),
    (
        "semantic_feedback_reports_a_tier_one_outcome",
        Fault::FeedbackFallsBack,
        appkit,
    ),
    (
        "a_stale_source_plays_on_the_window_actuator",
        Fault::StaleSourceRefused,
        android,
    ),
    (
        "semantic_feedback_reports_a_tier_one_outcome",
        Fault::FeedbackFallsBack,
        win32_pen,
    ),
    (
        "a_stale_source_plays_on_the_window_actuator",
        Fault::StaleSourceRefused,
        win32_pen,
    ),
    (
        "capabilities_match_what_plays",
        Fault::OverclaimedPatterns,
        win32_pen,
    ),
    (
        "capabilities_match_what_plays",
        Fault::OverclaimedPatterns,
        web,
    ),
    (
        "outgoing_drag_is_delivered_as_claimed",
        Fault::OverclaimedDrag,
        appkit,
    ),
    (
        "a_drag_source_starts_when_the_backend_declares",
        Fault::WrongDragTiming,
        win32,
    ),
    (
        "an_at_start_backend_never_escalates_mid_drag",
        Fault::WrongDragTiming,
        uikit_os_drag,
    ),
    (
        "start_decision_includes_sibling_presentation_with_identity_only_offer",
        Fault::WrongDragTiming,
        web,
    ),
    (
        "a_leaving_backend_escalates_when_the_pointer_leaves_the_window",
        Fault::WrongDragTiming,
        win32,
    ),
    (
        "menu_keys_arrive_as_the_bindings_name_them",
        Fault::MenuKeyUnidentified,
        win32,
    ),
    // XKB's keysym table names the menu key too.
    (
        "menu_keys_arrive_as_the_bindings_name_them",
        Fault::MenuKeyUnidentified,
        wayland,
    ),
    (
        "a_key_during_composition_is_the_input_methods",
        Fault::ComposingKeyFromEventOnly,
        web,
    ),
    (
        "a_key_during_composition_is_the_input_methods",
        Fault::ComposingKeyFromEventOnly,
        android,
    ),
    (
        "a_composition_reaches_the_field_in_order",
        Fault::ImeCommitKeepsComposing,
        wayland,
    ),
    (
        "a_cancelled_composition_leaves_the_field_as_it_was",
        Fault::ImeCancelCommits,
        appkit,
    ),
    // UIKit's cancel goes through the same client.
    (
        "a_cancelled_composition_leaves_the_field_as_it_was",
        Fault::ImeCancelCommits,
        uikit,
    ),
    (
        "each_composition_step_is_one_edit_of_the_field",
        Fault::ImeStepInTwoEdits,
        wayland,
    ),
    (
        "a_composition_reaches_the_field_in_order",
        Fault::ImeEndLost,
        web,
    ),
    (
        "a_composition_reaches_the_field_in_order",
        Fault::ImeEndLost,
        web_textarea,
    ),
    (
        "a_composition_reaches_the_field_in_order",
        Fault::ImeEndLost,
        win32,
    ),
    (
        "outgoing_drag_is_delivered_as_claimed",
        Fault::OverclaimedDrag,
        android_api_23,
    ),
    (
        "a_leaving_backend_escalates_when_the_pointer_leaves_the_window",
        Fault::WrongDragTiming,
        android,
    ),
    (
        "a_recorded_composition_replays_as_it_was_delivered",
        Fault::RedactingJournal,
        web,
    ),
    (
        "a_recorded_lifecycle_replays_as_it_was_reported",
        Fault::ReopenUntranslated,
        appkit,
    ),
    // The notices carry no text, so a redacting journal breaks the row's second session: the
    // window's snapshots, whose title it replaces.
    (
        "a_recorded_lifecycle_replays_as_it_was_reported",
        Fault::RedactingJournal,
        win32,
    ),
    (
        "recorded_preference_reads_replay_as_they_were_answered",
        Fault::JournalInstalledLate,
        android,
    ),
    (
        "recorded_display_reads_replay_as_they_were_answered",
        Fault::RedactingJournal,
        wayland,
    ),
    (
        "recorded_display_reads_replay_as_they_were_answered",
        Fault::JournalInstalledLate,
        uikit,
    ),
];

/// Every row of the table fails against the backend its fault breaks, and
/// holds for the same profile unbroken; no row is left without a fault.
#[test]
fn each_conformance_row_fails_against_a_broken_backend() {
    let mut failures = Vec::new();
    for &(row, fault, profile) in BROKEN {
        let healthy = run_backend_conformance(&mut SharedAssembly::new(profile()));
        // The Linux input method's rows run where it is built; Linux CI
        // holds them to their faults.
        if healthy.outcome(row) == Some(&RowOutcome::NotApplicable(NO_LINUX_HOST)) {
            continue;
        }
        if healthy.outcome(row) != Some(&RowOutcome::Held) {
            failures.push(format!(
                "{row}: does not hold unbroken: {:?}",
                healthy.outcome(row)
            ));
        }
        let broken = run_backend_conformance(&mut SharedAssembly::broken(profile(), fault));
        if !matches!(broken.outcome(row), Some(RowOutcome::Failed(_))) {
            failures.push(format!(
                "{row}: holds with {fault:?}: {:?}",
                broken.outcome(row)
            ));
        }
    }
    let report = run_backend_conformance(&mut SharedAssembly::new(win32()));
    for (row, _, _) in &report.rows {
        if !BROKEN.iter().any(|(broken, _, _)| broken == row) {
            failures.push(format!("{row}: no broken backend shows it can fail"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

mod cross_backend_physical_key_agreement {
    //! Cross-checks a curated set of physical keys that the Win32 and AppKit
    //! conversions both claim to name explicitly (see
    //! `flui_native::input::keys::scancode_to_code`'s and
    //! `flui_native::input::apple::keys::keycode_to_code`'s own module docs)
    //! against the W3C `code` each row names, so a future edit to either table
    //! that silently retargets a shared physical key is caught here instead of
    //! only shipping as a per-backend behavior change. Win32/AppKit scancodes
    //! and keycodes are transcribed directly from those modules' own match
    //! arms — read there before adding a row, since only the values THOSE
    //! tables actually use are meaningful cross-checks.
    //!
    //! Coverage is representative, not exhaustive: only keys where a
    //! meaning-preserving correspondence between the W3C name and both native
    //! id spaces (a Win32 scancode, an AppKit keycode) is unambiguous. Two
    //! families are deliberately excluded with a reason rather than silently
    //! omitted:
    //! - Win32's `KanaMode` (scancode `0x70`) has no AppKit counterpart —
    //!   the AppKit table maps its Kana key straight to `Lang1` (matching
    //!   Win32's *separate* `Lang1` scancode `0x72`), per the W3C code
    //!   registry's own platform-conditional reuse of the `Lang1`/`Lang2`
    //!   slots (Japanese Mac Eisu/Kana vs. Korean Hangul/Hanja) — not a
    //!   defect, so `KanaMode` stays a Win32-only row below.
    //! - Browser/media/launch keys (`BrowserBack`, `MediaPlayPause`, …) have
    //!   no AppKit table entries at all; those rows carry a Win32
    //!   scancode only.

    use flui_native::input::apple::keys::keycode_to_code;
    use flui_native::input::keys::scancode_to_code;

    /// `(W3C code, Win32 (scancode, extended), AppKit keycode)`.
    /// `None` means that backend has no table entry for this key.
    type PhysicalKeyRow = (&'static str, Option<(u16, bool)>, Option<u16>);

    const PHYSICAL_KEYS: &[PhysicalKeyRow] = &[
        // Letters/digits/punctuation (a sample, not all 26+10).
        ("KeyA", Some((0x001E, false)), Some(0x00)),
        ("Digit1", Some((0x0002, false)), Some(0x12)),
        ("Minus", Some((0x000C, false)), Some(0x1B)),
        ("Equal", Some((0x000D, false)), Some(0x18)),
        ("BracketLeft", Some((0x001A, false)), Some(0x21)),
        ("BracketRight", Some((0x001B, false)), Some(0x1E)),
        ("Semicolon", Some((0x0027, false)), Some(0x29)),
        ("Quote", Some((0x0028, false)), Some(0x27)),
        ("Backquote", Some((0x0029, false)), Some(0x32)),
        ("Backslash", Some((0x002B, false)), Some(0x2A)),
        ("Comma", Some((0x0033, false)), Some(0x2B)),
        ("Period", Some((0x0034, false)), Some(0x2F)),
        ("Slash", Some((0x0035, false)), Some(0x2C)),
        // Editing / whitespace.
        ("Enter", Some((0x001C, false)), Some(0x24)),
        ("Escape", Some((0x0001, false)), Some(0x35)),
        ("Tab", Some((0x000F, false)), Some(0x30)),
        ("Space", Some((0x0039, false)), Some(0x31)),
        ("Backspace", Some((0x000E, false)), Some(0x33)),
        ("CapsLock", Some((0x003A, false)), Some(0x39)),
        // Sided modifiers.
        ("ShiftLeft", Some((0x002A, false)), Some(0x38)),
        ("ShiftRight", Some((0x0036, false)), Some(0x3C)),
        ("ControlLeft", Some((0x001D, false)), Some(0x3B)),
        ("ControlRight", Some((0x001D, true)), Some(0x3E)),
        ("AltLeft", Some((0x0038, false)), Some(0x3A)),
        ("AltRight", Some((0x0038, true)), Some(0x3D)),
        ("MetaLeft", Some((0x005B, true)), Some(0x37)),
        ("MetaRight", Some((0x005C, true)), Some(0x36)),
        // Navigation cluster.
        ("ArrowLeft", Some((0x004B, true)), Some(0x7B)),
        ("ArrowRight", Some((0x004D, true)), Some(0x7C)),
        ("ArrowUp", Some((0x0048, true)), Some(0x7E)),
        ("ArrowDown", Some((0x0050, true)), Some(0x7D)),
        ("Home", Some((0x0047, true)), Some(0x73)),
        ("End", Some((0x004F, true)), Some(0x77)),
        ("PageUp", Some((0x0049, true)), Some(0x74)),
        ("PageDown", Some((0x0051, true)), Some(0x79)),
        // Apple's Insert/Delete labeling is a documented cross-platform
        // divergence in position, not in the `Code` value each produces.
        ("Insert", Some((0x0052, true)), Some(0x72)),
        ("Delete", Some((0x0053, true)), Some(0x75)),
        // NumLock: Win32's own key vs. the Mac numpad Clear key.
        ("NumLock", Some((0x0045, true)), Some(0x47)),
        // Numpad cluster.
        ("Numpad0", Some((0x0052, false)), Some(0x52)),
        ("Numpad1", Some((0x004F, false)), Some(0x53)),
        ("Numpad2", Some((0x0050, false)), Some(0x54)),
        ("Numpad3", Some((0x0051, false)), Some(0x55)),
        ("Numpad4", Some((0x004B, false)), Some(0x56)),
        ("Numpad5", Some((0x004C, false)), Some(0x57)),
        ("Numpad6", Some((0x004D, false)), Some(0x58)),
        ("Numpad7", Some((0x0047, false)), Some(0x59)),
        ("Numpad8", Some((0x0048, false)), Some(0x5B)),
        ("Numpad9", Some((0x0049, false)), Some(0x5C)),
        ("NumpadAdd", Some((0x004E, false)), Some(0x45)),
        ("NumpadSubtract", Some((0x004A, false)), Some(0x4E)),
        ("NumpadMultiply", Some((0x0037, false)), Some(0x43)),
        ("NumpadDivide", Some((0x0035, true)), Some(0x4B)),
        ("NumpadDecimal", Some((0x0053, false)), Some(0x41)),
        ("NumpadEnter", Some((0x001C, true)), Some(0x4C)),
        ("NumpadEqual", Some((0x0059, false)), Some(0x51)),
        ("NumpadComma", Some((0x007E, false)), Some(0x5F)),
        // System / IME keys.
        ("ContextMenu", Some((0x005D, true)), Some(0x6E)),
        ("Lang1", Some((0x0072, false)), Some(0x68)),
        ("Lang2", Some((0x0071, false)), Some(0x66)),
        ("IntlBackslash", Some((0x0056, false)), Some(0x0A)),
        ("IntlRo", Some((0x0073, false)), Some(0x5E)),
        ("IntlYen", Some((0x007D, false)), Some(0x5D)),
        // Media keys.
        ("AudioVolumeUp", Some((0x0030, true)), Some(0x48)),
        ("AudioVolumeDown", Some((0x002E, true)), Some(0x49)),
        ("AudioVolumeMute", Some((0x0020, true)), Some(0x4A)),
        // Function keys, including the F13-F20 band all three tables cover.
        ("F1", Some((0x003B, false)), Some(0x7A)),
        ("F12", Some((0x0058, false)), Some(0x6F)),
        ("F13", Some((0x0064, false)), Some(0x69)),
        ("F14", Some((0x0065, false)), Some(0x6B)),
        ("F15", Some((0x0066, false)), Some(0x71)),
        ("F16", Some((0x0067, false)), Some(0x6A)),
        ("F17", Some((0x0068, false)), Some(0x40)),
        ("F18", Some((0x0069, false)), Some(0x4F)),
        ("F19", Some((0x006A, false)), Some(0x50)),
        ("F20", Some((0x006B, false)), Some(0x5A)),
        // Win32-only families: no AppKit table entry exists for these.
        ("ScrollLock", Some((0x0046, false)), None),
        ("Pause", Some((0x0045, false)), None),
        ("PrintScreen", Some((0x0037, true)), None),
        ("Power", Some((0x005E, true)), None),
        ("KanaMode", Some((0x0070, false)), None),
        ("Convert", Some((0x0079, false)), None),
        ("NonConvert", Some((0x007B, false)), None),
        ("F21", Some((0x006C, false)), None),
        ("F24", Some((0x0076, false)), None),
        ("BrowserBack", Some((0x006A, true)), None),
        ("BrowserForward", Some((0x0069, true)), None),
        ("BrowserRefresh", Some((0x0067, true)), None),
        ("BrowserSearch", Some((0x0065, true)), None),
        ("BrowserFavorites", Some((0x0066, true)), None),
        ("BrowserStop", Some((0x0068, true)), None),
        ("BrowserHome", Some((0x0032, true)), None),
        ("MediaPlayPause", Some((0x0022, true)), None),
        ("MediaStop", Some((0x0024, true)), None),
        ("MediaTrackNext", Some((0x0019, true)), None),
        ("MediaTrackPrevious", Some((0x0010, true)), None),
        ("MediaSelect", Some((0x006D, true)), None),
        ("LaunchApp1", Some((0x006B, true)), None),
        ("LaunchApp2", Some((0x0021, true)), None),
        ("LaunchMail", Some((0x006C, true)), None),
    ];

    /// The Win32 and AppKit tables name every shared physical key by its W3C
    /// `code`.
    #[test]
    fn physical_keys_agree_across_backends() {
        let mut disagreements = Vec::new();
        for &(code, win32, appkit) in PHYSICAL_KEYS {
            if let Some((scancode, extended)) = win32 {
                let win32_result = scancode_to_code(scancode, extended);
                if win32_result.as_str() != code {
                    disagreements.push(format!("{code}: win32={win32_result:?}"));
                }
            }
            if let Some(keycode) = appkit {
                let appkit_result = keycode_to_code(keycode);
                if appkit_result.as_str() != code {
                    disagreements.push(format!("{code}: appkit={appkit_result:?}"));
                }
            }
        }
        assert!(
            disagreements.is_empty(),
            "{} cross-backend disagreement(s):\n{}",
            disagreements.len(),
            disagreements.join("\n")
        );
    }
}
