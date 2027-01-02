//! What test doubles of the platform contracts share (ADR-0243), compiled
//! only with the `testing` feature: production code has no use for any of it.
//!
//! [`MockWindow`] is the one double of [`PlatformWindow`](crate::PlatformWindow):
//! a test that needs a window and not a host builds it, standalone or over a
//! host's window, instead of implementing the trait; [`NoNativeSurface`] is
//! the surface target of a window with no native surface.
//!
//! The doubles of the contracts this crate owns (ADR-0243 D4): `FakeHaptics`, the recording
//! [`PlatformHaptics`](crate::haptics::PlatformHaptics) a scenario asserts against,
//! `ScriptedHttp`, the [`HttpClient`](crate::http::HttpClient) a headless host
//! registers so no test reaches the network, and
//! `ScriptedLauncher`, the scripted [`LauncherBackend`](crate::launch::LauncherBackend),
//! `RecordedSounds`, the recording [`SoundBackend`](crate::sound::SoundBackend), and
//! `MemoryAssets`, the [`AssetSource`](crate::assets::AssetSource) a test hands its host
//! its assets through, and
//! `ScriptedActivity`, the [`ActivityBridge`](crate::capability::ActivityBridge) of an Android
//! Activity a test plays, and
//! `RecordingTextStoreHost`, the recording [`TextStoreHost`](crate::text::store::TextStoreHost)
//! a pull-model text test asserts against, and
//! `RecordingWindowHandler`, the recording [`WindowHandler`](crate::WindowHandler)
//! a window test asserts against.
//!
//! A double whose service answers later is built on the scenario primitive,
//! [`capability::scripted`](crate::capability::scripted), so its answers are
//! matched by request, missing ones are typed failures and time is the
//! scenario's clock. Four doubles are not, each for its contract's sake:
//! `ScriptedActivity` answers a request after the Activity and the run that
//! took it ended, which no step of one scenario can;
//! `FakeHaptics` answers synchronously through a window's trait object, with
//! no completion to settle; `ScriptedHttp` serves a `Send + Sync` client
//! whose futures run off the owner thread (ADR-0280), where an owner-local
//! scenario cannot reach, so it fails a URL nobody scripted with
//! [`HttpError::Connect`](crate::http::HttpError::Connect) naming it and,
//! attached to a scenario (`ScriptedHttp::report_to`), reports it into the
//! scenario's ledger; and [`MemoryStorage`] is a store,
//! not a script, behind the `Send + Sync` storage contract, with nothing a
//! request could be unexpected against.
//!
//! `xvfb` is no double: on Linux it starts an X server, for a test that opens a window on a real one.

mod activity;

pub use activity::{OfferedActivity, ScriptedActivity, ScriptedAnswer};

mod assets;

pub use assets::MemoryAssets;

mod haptics;

pub use haptics::{FakeHaptics, HapticCall, HapticPlay};

mod http;

pub use http::{ScriptedHttp, ScriptedResponse};

mod launcher;
mod sound;
mod spelling;
mod video;
mod web_page;

pub use launcher::{LaunchRequest, ScriptedLauncher};
pub use sound::RecordedSounds;
pub use spelling::WordListChecker;
#[cfg(not(target_arch = "wasm32"))]
pub use video::conformance::{VideoHost, conformance as video_conformance};
pub use video::{ScriptedPlayer, ScriptedVideo, VideoCall};
#[cfg(not(target_arch = "wasm32"))]
pub use web_page::conformance::{EngineHost, EngineProcess, conformance as web_page_conformance};
pub use web_page::{PageCall, ScriptedEngine, ScriptedPage};

pub mod mock_window;

pub use mock_window::{MockWindow, WindowCall};

mod storage;

pub use storage::{CommitBarrier, CopyHold, MemoryStorage, ReadHold, RunId, WriteHold};

mod text_store_host;

pub use text_store_host::{RecordingAutofill, RecordingTextStoreHost, StoreHostCall};

mod window_handler;

pub use window_handler::{HandlerCall, RecordingWindowHandler};

#[cfg(target_os = "linux")]
pub mod xvfb;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

/// The surface target of a window double with no native surface: both handle
/// queries answer [`HandleError::Unavailable`], and
/// [`pre_present_notify`](crate::SurfaceTarget::pre_present_notify) returns at
/// once, since nothing presents into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoNativeSurface;

impl HasWindowHandle for NoNativeSurface {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl HasDisplayHandle for NoNativeSurface {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl crate::SurfaceTarget for NoNativeSurface {
    /// Nothing presents into a surface that does not exist.
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: crate::SwapChainStatistics,
    ) {
    }

    fn keep_past_close(&self) {}
}
