//! Pointer delivery: hit testing, the interaction lane, routing, capture and
//! hover tracking, and the resampling of raw input to frame time.
//!
//! - [`HitTestResult`] - Spatial hit testing
//! - [`InteractionLane`] - Owner-local storage of the handlers a route invokes
//! - [`PointerRouter`] - Global and per-pointer routes
//! - [`PointerCapture`] - Exclusive delivery of a contact to one target
//! - [`MouseTracker`] - Mouse enter/exit/hover tracking
//! - [`PointerEventResampler`] - Resampling raw input at frame time
//! - [`TapRegionRegistry`] - The regions a contact is classified against at its down
//!
//! [`crate::binding::GestureBinding`] retains pointer hit routes resolved by
//! [`InteractionLane`].

mod hit_revision;
mod hit_test;
pub(crate) mod interaction_lane;
pub(crate) mod mouse_tracker;
pub(crate) mod pointer_capture;
mod pointer_router;
mod resampler;
mod sampling_clock;
mod tap_region;
mod wheel_preferences;

pub use hit_revision::HitRevision;
pub use hit_test::{
    CursorRequest, EventPropagation, FirstClickTarget, HitMetadata, HitPaths, HitTestBehavior,
    HitTestEntry, HitTestResult, RenderId, TransformGuard,
};
pub(crate) use hit_test::{PanZoomRoute, ScrollRoute, localize_point, transform_pointer_event};
pub(crate) use interaction_lane::OwnerLatch;
pub use interaction_lane::{
    HitTestHandle, HitTestProbe, HitTestSnapshot, InteractionDispatchError,
    InteractionDispatchHandle, InteractionLane, LocalPayloadTarget, MouseEnterCallback,
    MouseExitCallback, MouseHoverCallback, MouseRegionCallbacks, MouseRegionTarget,
    PanZoomDispatch, PanZoomTarget, PathClipTarget, PointerDispatch, PointerTarget,
    PointerTargetHandler, PressProbe, ResolvedRouteToken, RouteResolution, RouteResolutionMiss,
    ScrollTarget, ShaderMaskTarget, SmartZoomDispatch, SmartZoomTarget, TargetMark,
    read_path_clip_target, resolve_local_payload, resolve_path_clip_target,
    resolve_shader_mask_target,
};
pub(crate) use interaction_lane::{LocalPayloadId, PanZoomAdmissionAuthority, PanZoomRetirement};
pub use mouse_tracker::{
    CursorChange, CursorChangeCallback, MouseTracker, MouseTrackerAnnotation, PointerMotionKind,
};
pub use pointer_capture::{PointerCapture, PointerCaptureError};
pub use pointer_router::{GlobalPointerHandler, PointerRouteHandler, PointerRouter};
pub use resampler::{DEFAULT_RESAMPLE_LOOKBACK, PointerEventResampler};
pub use sampling_clock::{DEFAULT_SAMPLE_PERIOD, SamplingClock};
pub use tap_region::{
    DownHit, TapContactId, TapOrigin, TapPhase, TapRegionCell, TapRegionEvent, TapRegionGroup,
    TapRegionId, TapRegionMember, TapRegionRegistration, TapRegionRegistry, TapRegionScopeMark,
    TapSide,
};
pub use wheel_preferences::{WheelPreferencesProvider, WheelPreferencesSource};
