//! Platform contracts for FLUI.
//!
//! This crate holds what the framework, plugins and tests program against
//! when they talk to the platform, and nothing that implements it:
//!
//! - the capability traits [`PlatformTextInput`], [`PlatformHaptics`](haptics::PlatformHaptics) and
//!   the data-transfer transport
//!   ([`transfer::DragTransport`], ADR-0312);
//! - the display vocabulary: [`DisplaySnapshot`], [`DisplayDescription`], the opaque
//!   [`DisplayId`] a [`DisplayRegistry`] issues, the validated
//!   [`RefreshPeriod`] (ADR-0236), and each display's colour profile
//!   ([`DisplayColor`]: its [`SurfaceColorSpace`] and [`Headroom`]);
//! - the byte-storage capability [`Storage`] and its vocabulary
//!   ([`StorageName`], [`StoredVersion`], [`WriteMode`], [`StorageError`]) and
//!   the directory an application's values live in ([`AppDataDir`]);
//! - the text store an input method pulls from ([`TextStore`](text::store::TextStore) and the rest of
//!   [`text::store`], ADR-0090);
//! - the input vocabulary ([`PlatformInput`], [`DispatchEventResult`],
//!   [`DragDropEvent`] and the conversion helpers) and the handle-less input capabilities
//!   ([`input::capabilities`], ADR-0213);
//! - the two haptic tiers, their requests and outcomes ([`haptics`], ADR-0210);
//! - the per-window contract [`PlatformWindow`] and the window vocabulary
//!   ([`WindowId`], [`WindowOptions`],
//!   [`WindowExecutionState`], the [`Cursor`] it shows and the errors window
//!   operations return);
//! - the window state contract: the [`WindowState`] snapshot a window
//!   publishes, the [`WindowCommand`]s it takes and the
//!   [`WindowCapabilities`] that say which (ADR-0237);
//! - the [`WindowHandler`] a window is opened with: one method per obligation
//!   the window has towards the code that opened it (ADR-0254 §4);
//! - one vocabulary for absence: [`Unsupported`] and its
//!   [`UnsupportedReason`], which every error that can mean "not here"
//!   embeds, and [`Availability`] (ADR-0151 §4).
//!
//! No OS, AccessKit or tokio type may appear here (ADR-0082 §1). That
//! is the point of the crate: naming a contract must not link a backend, so a
//! framework crate or plugin that names or implements a capability depends on
//! this crate, stays free of every OS stack and builds without
//! `flui-native`. The one AccessKit-speaking window capability, the
//! accessibility bridge, is reached through `flui_native::HostWindow`, a
//! subtrait of [`PlatformWindow`] that only the composition root sees.
//!
//! The host-facing `Platform` trait, the owner-thread capability, the
//! host-side window subtrait and every OS backend live in `flui-native`,
//! which re-exports none of it: each item has its one path here. Only
//! composition roots depend on `flui-native` (ADR-0082 §2).
//!
//! [`PlatformInput`] carries FLUI's owned vocabulary (ADR-0143), defined in
//! [`input::pointer`], [`input::keyboard`] and [`EventTime`]. Upstream translator
//! types stay behind the backend boundary.
//!
//! # Implementing a capability without a backend
//!
//! ```
//! use std::cell::RefCell;
//! use std::rc::Rc;
//!
//! use flui_platform::{haptics::PlatformHaptics, PlatformTextInput};
//! use flui_platform::HapticFeedback;
//! use flui_foundation::geometry::{Bounds, Point, Size};
//!
//! #[derive(Default)]
//! struct Recorder {
//!     ime_allowed: RefCell<Vec<bool>>,
//!     feedback: RefCell<Vec<HapticFeedback>>,
//! }
//!
//! impl PlatformTextInput for Recorder {
//!     fn set_ime_allowed(&self, allowed: bool) {
//!         self.ime_allowed.borrow_mut().push(allowed);
//!     }
//!
//!     fn set_ime_cursor_area(&self, _area: Bounds) {}
//!
//!     fn discard_composition(&self) {}
//!
//!     fn set_field_status(&self, _status: flui_platform::text::store::TextStoreStatus) {}
//! }
//!
//! impl PlatformHaptics for Recorder {
//!     fn perform(&self, feedback: HapticFeedback) {
//!         self.feedback.borrow_mut().push(feedback);
//!     }
//! }
//!
//! let recorder = Rc::new(Recorder::default());
//! let text_input: Rc<dyn PlatformTextInput> = recorder.clone();
//! let haptics: Rc<dyn PlatformHaptics> = recorder.clone();
//!
//! text_input.set_ime_allowed(true);
//! text_input.set_ime_cursor_area(Bounds::new(
//!     Point::new(0.0, 0.0),
//!     Size::new(10.0, 20.0),
//! ));
//! haptics.perform(HapticFeedback::LightImpact);
//!
//! assert_eq!(*recorder.ime_allowed.borrow(), [true]);
//! assert_eq!(
//!     *recorder.feedback.borrow(),
//!     [HapticFeedback::LightImpact]
//! );
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]
// A `_` arm must not absorb a variant added later; see the
// `wildcard_enum_match_arm` entry in the workspace `Cargo.toml`.
#![warn(clippy::wildcard_enum_match_arm)]

// The contract is grouped by area (ADR-0151 §2): `window`, `input`, `text`,
// `display`, `preferences`, `transfer`, `haptics` and `capability`, beside
// the single modules that section keeps at the root (`unsupported`, `notice`,
// `system_chrome`, `storage`, `target_platform`) and the services that are
// not an area of their own. Each item has one public path: the everyday names
// are re-exported at the root from an area's private modules, and the rest
// keep the path of the area's public module (`input::pointer`,
// `text::store`, `transfer::drag`, `window::os_options`). The exceptions are
// items another crate defines and this contract's signatures name, re-exported
// so a reader of the contract finds them beside it: `flui-foundation`'s
// `PressId` (`input::pointer::PressId`), `FirstPanic` (`capability::FirstPanic`)
// and `MemoryPressureLevel` (at the root), and `cursor-icon`'s `CursorIcon` (at
// the root, ADR-0089). The areas
// import in one direction: `window` names `input`, `text`, `transfer`,
// `haptics`, `display` and `preferences`; `input` names `text` and
// `transfer`; `haptics` names `input`; `capability` names `window`, and
// `window` names nothing of `capability`
// (`the_window_area_names_nothing_of_the_capability_area`).
pub mod assets;
mod backoff;
pub mod capability;
mod display;
mod engine_value;
mod environment;
pub mod executor;
pub mod file;
mod flag_set;
pub mod haptics;
mod held_engine;
pub mod http;
pub mod input;
pub mod launch;
mod launch_key;
pub mod menu;
pub mod native_view;
mod notice;
mod opened;
mod owner_wait;
mod preferences;
pub mod sandbox;
pub mod sound;
mod storage;
mod system_chrome;
mod system_failure;
mod system_navigation;
mod target_platform;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod transfer;
mod unsupported;
pub mod video;
pub mod web_page;
pub mod window;

/// Popups past a window's edge (ADR-0536): where one goes beside its anchor,
/// where a window says one may go, and what a window is asked of one.
pub mod popup {
    pub use crate::window::popup::{
        Corner, NoFit, PlacedPopup, PlacementAlignment, PlacementSide, PopupArea, PopupCommand,
        PopupDismissal, PopupEvent, PopupGeneration, PopupPage, PopupPlacement, PopupShow,
        PopupSurface, PopupSurfaceChange, Positioner, ShownPopups, WorkAreas,
    };
}

pub use backoff::Backoff;
/// The system cursor shapes a [`Cursor::Icon`] names: the
/// `cursor-icon` crate's, which ADR-0089 allows in stable signatures.
pub use cursor_icon::CursorIcon;
pub use display::{
    ColorGamut, DesktopOrigin, DisplayBounds, DisplayColor, DisplayDescription, DisplayId,
    DisplayIdsExhausted, DisplayKey, DisplayParts, DisplayPixels, DisplayRegistry, DisplayRevision,
    DisplayRevisionExhausted, DisplaySnapshot, DynamicRange, FrameRateHint, Headroom,
    InvalidDisplayBounds, InvalidHeadroom, InvalidRefreshPeriod, RefreshPeriod, SubpixelOrder,
    SurfaceColorSpace, WindowDisplay,
};
pub use engine_value::EngineValue;
pub use environment::{Environment, OsRelease};
pub use haptics::feedback::HapticFeedback;
pub use input::event::{
    DispatchEventResult, DragDropEvent, EmptyPointerFrame, PlatformInput, PointerFrame,
};
pub use input::event_time::EventTime;
pub use launch_key::{LaunchKey, MAX_LAUNCH_KEY_LEN, PAGE_LAUNCH_GLOBAL};
pub use notice::{
    HostNotice, MemoryPressureLevel, SessionEndAnswer, SessionEndBlock, SessionEndBlockError,
    SessionEndPhase, SessionEndRequest, SessionEndSupport, SystemNotice,
};
pub use opened::{
    Launch, MAX_OPENED_ITEMS, MAX_OPENED_URL_LEN, OPEN_LINK_ACTION, OpenTarget, OpenedFile,
    OpenedItems, OpenedOverflow,
};
pub use owner_wait::OwnerWait;
pub use preferences::language_list::LanguageList;
pub use preferences::locale::{InvalidLocale, Locale};
pub use preferences::regional::{
    HourCycle, InvalidRegionalFormat, MeasurementSystem, NumberingSystem, RegionOverride,
    RegionalFormats, RegionalParts, Weekday,
};
pub use preferences::{
    Distance, DurationScale, FlingSpeeds, GestureGeometry, GestureParts, GesturePreferences,
    InvalidPreference, MotionPreference, NativeMouseGeometry, NativeTouchGeometry, PreferenceParts,
    ScrollBarParts, ScrollBarPreferences, ScrollBarVisibility, ScrollTrackClick, SrgbColor,
    SystemPreferences, TextSmoothing, TextWeightPreference, WheelParts, WheelPreferences,
    WheelStep,
};
pub use storage::{
    AppDataDir, CopiedAside, InvalidAppDataDir, Storage, StorageError, StorageFuture, StorageName,
    StoredValue, StoredVersion, StoredVersionBuilder, WriteMode,
};
pub use system_chrome::{PlatformSystemChrome, SystemBar, SystemUiOverlayStyle};
pub use system_failure::{BrowserException, SystemFailure};
pub use system_navigation::{
    BackGestureEdge, BackGestureEvent, PlatformSystemNavigation, SystemNavigationState,
};
pub use target_platform::TargetPlatform;
pub use text::ime::ImeEvent;
pub use text::input::PlatformTextInput;
pub use transfer::clipboard::{
    ClipboardAsk, ClipboardEntryId, ClipboardError, ClipboardExpiry, ClipboardExpiryError,
    ClipboardFormat, ClipboardPayloadRead, ClipboardRead, ClipboardWrite, ClipboardWritten,
    Concealment, ExpiryClearing,
};
pub use unsupported::{Availability, CapabilityAbsence, Unsupported, UnsupportedReason};
pub use window::attention::Attention;
pub use window::brightness::Brightness;
pub use window::capabilities::{
    CapabilityParts, OccludedSurface, PublicationMint, WindowCapabilities, WindowCapability,
};
pub use window::cursor::{Cursor, CursorError, CursorGrab, CursorImage, CursorImageError};
pub use window::frame::{
    AppTitleBar, ControlsOffset, InvalidControlsOffset, SystemControls, WindowFrame,
};
pub use window::frame_request::{FramePresented, FrameRequest};
pub use window::geometry::{
    InvalidGeometry, MAX_SURFACE_EXTENT, NormalGeometry, WindowExtent, WindowGeometry,
    WindowPosition,
};
pub use window::handler::{CloseDecision, FrameRequestOutcome, SurfaceChange, WindowHandler};
pub use window::icon::{IconImage, IconImageError, WindowIcon, WindowIconError};
pub use window::insets::{
    InsetCurve, InsetMotion, InvalidInsets, KeyboardPlacement, SoftKeyboard, WindowInsets,
};
pub use window::layers::{CompositionSurface, SurfaceLayers};
pub use window::options::{
    InputLatency, InvalidWindowOption, OpeningGeometry, WindowExecutionState, WindowId,
    WindowIdMint, WindowMaterial, WindowOption, WindowOptions, WindowReveal,
};
pub use window::placement::{PlacementError, PlacementOffset, ResolvedPlacement, WindowPlacement};
pub use window::platform_window::{PlatformWindow, PreferenceQueryError, WindowAt};
pub use window::portal_parent::{PortalParent, PortalParentAnswer};
pub use window::screen_orientation::ScreenOrientation;
pub use window::state::{
    AdmissionError, AdmittedCommand, ApplyError, AspectRatio, CloseAsker, CommandRefusal,
    PlatformFailure, SizeConstraints, SubmitError, WindowCommand, WindowControl, WindowFocus,
    WindowInteraction, WindowLevel, WindowMode, WindowRevision, WindowRevisionExhausted,
    WindowState, WindowStateParts,
};
pub use window::surface_target::{
    DisplayConnection, DxgiFrameStatistics, DxgiShown, DxgiStatistics, FramePacing,
    RedrawRequester, SettledFrames, SurfaceTarget, SwapChainStatistics,
};
pub use window::swap_chain::{NewSwapChain, RoomSignal};
