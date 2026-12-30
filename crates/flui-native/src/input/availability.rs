//! Every backend's input availability table, as pure functions (ADR-0213).
//!
//! Each answers what that backend's input path delivers in an OS session, as
//! the code stands: `Native` is delivered by the OS path, `Emulated` is
//! synthesized from other input, `Unavailable` has no path. Presence is not
//! here: a backend adds the device kinds attached now from its
//! [`DeviceRegistry`](super::assembly::DeviceRegistry) with
//! [`InputCapabilities::with_present`]. The functions are cfg-free so Linux CI
//! runs every backend's table.

use flui_platform::Availability;
use flui_platform::input::capabilities::InputCapabilities;

use Availability::{Emulated, Native};

/// The native Win32 backend: pointer messages carry pen input. A window whose
/// DirectManipulation viewport initialised (`direct_manipulation`) delivers
/// the precision touchpad's phased scrolling, pinch and resting fingers;
/// without one, wheel messages have no phases and there are no trackpad
/// gestures. Swipes of three fingers or more are the shell's (task view,
/// desktops) and never reach a window. Every window
/// starts OS drag sessions through OLE (`DoDragDrop`). The chrome regions
/// answer `WM_NCHITTEST` (ADR-0286); Windows starts its edge swipes whatever a
/// window says, so gesture exclusion is not honoured.
#[must_use]
pub const fn windows(direct_manipulation: bool) -> InputCapabilities {
    let builder = InputCapabilities::builder()
        .pen(Native)
        .outgoing_drag(Native)
        .window_move(Native)
        .window_resize(Native)
        .caption_buttons(Native)
        .native_views(Native);
    if direct_manipulation {
        builder
            .precise_scroll(Native)
            .trackpad_gestures(Native)
            .touchpad_hold(Native)
            .build()
    } else {
        builder.build()
    }
}

/// The native AppKit backend: phased precise scrolling, magnify/rotate
/// gestures and fingers resting on the trackpad (a scroll's `MayBegin`), and a
/// left press on a move area of a title bar the application draws moves the
/// window (`performWindowDragWithEvent:`). AppKit reports a swipe of several
/// fingers only as its finished direction (`swipeWithEvent:`, under the
/// system's "swipe between pages" setting), with no travel, so no swipe is
/// delivered. AppKit keeps the resize borders and draws the caption buttons
/// itself, so their regions are not honoured. A first-click region decides
/// whether the click that activates a window is delivered, marked
/// (`acceptsFirstMouse:`). Tablet proximity and point events carry pen
/// pressure, tilt, twist and tangential pressure.
/// A window starts OS drag sessions (`beginDraggingSessionWithItems:event:source:`).
#[must_use]
pub const fn macos() -> InputCapabilities {
    InputCapabilities::builder()
        .pen(Native)
        .precise_scroll(Native)
        .trackpad_gestures(Native)
        .touchpad_hold(Native)
        .window_move(Native)
        .first_click(Native)
        .outgoing_drag(Native)
        .native_views(Native)
        .build()
}

/// The UIKit backend: Pencil touches carry pen input; UIKit lifts the drags out of a window; system-gesture
/// exclusion regions defer the screen edges they reach
/// (`preferredScreenEdgesDeferringSystemGestures`).
#[must_use]
pub const fn ios() -> InputCapabilities {
    InputCapabilities::builder()
        .pen(Native)
        .system_gesture_exclusion(Native)
        .outgoing_drag(Native)
        .native_views(Native)
        .build()
}

/// The input APIs above the floor an Android window has, from the device's API
/// level and the view's installation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct AndroidInputApis {
    /// `View.setSystemGestureExclusionRects` (API 29).
    pub gesture_exclusion: bool,
    /// The touchpad gesture axes of `MotionEvent` (API 34).
    pub touchpad_gestures: bool,
    /// `FluiView.startDragAndDrop`: API 24, and the view installed (ADR-0348).
    pub drag_source: bool,
}

/// The Android backend with `apis`: stylus motion events carry pen input;
/// system-gesture exclusion regions reach the decor view's
/// `setSystemGestureExclusionRects`; a touchpad's two-finger scroll and pinch
/// arrive as gesture axes, delivered as phased scrolling and `PanZoom`. A
/// swipe of three fingers or more drives the system's navigation (back, home,
/// recent apps) and reports its travel only as a fraction of the touchpad, so
/// it is not delivered; Android reports no resting fingers. Outgoing drags
/// start through `FluiView.startDragAndDrop`; without it every drag stays in
/// its window.
#[must_use]
pub const fn android(apis: AndroidInputApis) -> InputCapabilities {
    let mut builder = InputCapabilities::builder().pen(Native);
    if apis.gesture_exclusion {
        builder = builder.system_gesture_exclusion(Native);
    }
    if apis.touchpad_gestures {
        builder = builder.precise_scroll(Native).trackpad_gestures(Native);
    }
    if apis.drag_source {
        builder = builder.outgoing_drag(Native);
    }
    builder.build()
}

/// The web backend: pointer events carry pen input; wheel events have no
/// phases. A trackpad pinch arrives as WebKit gesture events where the
/// browser has them (`gesture_events`), and otherwise is decoded from
/// Control-held wheel events, which a Control-held mouse wheel can also send
/// (`input::web` decodes it). Every canvas starts HTML drags, at `dragstart`
/// ([`WEB_DRAG_START`]).
#[must_use]
pub const fn web(gesture_events: bool) -> InputCapabilities {
    InputCapabilities::builder()
        .pen(Native)
        .trackpad_gestures(if gesture_events { Native } else { Emulated })
        .outgoing_drag(Native)
        .native_views(Native)
        .build()
}

/// The protocols beside `wl_seat` a Wayland compositor offers for input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct WaylandInputGlobals {
    /// `wl_data_device_manager` at version 3, whose sources hear the drop and
    /// the finish: a window starts drag sessions.
    pub data_device: bool,
    /// `zwp_tablet_manager_v2`: pens and other tablet tools.
    pub tablet: bool,
    /// `zwp_pointer_gestures_v1`: a touchpad's pinch and swipe.
    pub pointer_gestures: bool,
    /// `zwp_pointer_gestures_v1` at version 3: fingers resting on a touchpad
    /// (`zwp_pointer_gesture_hold_v1`).
    pub pointer_gesture_hold: bool,
}

/// The native Wayland backend with the compositor's `globals`: a touchpad's
/// two-finger scrolling arrives as `wl_pointer` axis frames from a finger
/// source with a stop at the lift, delivered as phased precise scrolling;
/// pens arrive through `tablet-v2` and a touchpad's pinch and swipe through
/// `pointer-gestures`, its hold through that protocol's version 3, where the
/// compositor has them (a compositor keeps the swipes it binds to its own
/// gestures). No system gesture can
/// be excluded. A window starts OS drag sessions through `wl_data_device`
/// (`start_drag`) where the compositor offers its manager at version 3. A window
/// whose application draws the title bar keeps the margins of its own frame,
/// and the compositor moves and resizes it from its regions
/// (`xdg_toplevel.move` and `resize`, ADR-0286 §11); no compositor draws
/// caption buttons around it.
#[must_use]
pub const fn wayland(globals: WaylandInputGlobals) -> InputCapabilities {
    let mut builder = InputCapabilities::builder()
        .precise_scroll(Native)
        .window_move(Native)
        .window_resize(Native);
    if globals.data_device {
        builder = builder.outgoing_drag(Native);
    }
    if globals.tablet {
        builder = builder.pen(Native);
    }
    if globals.pointer_gestures {
        builder = builder.trackpad_gestures(Native).touchpad_swipe(Native);
    }
    if globals.pointer_gesture_hold {
        builder = builder.touchpad_hold(Native);
    }
    builder.build()
}

/// The native X11 backend: XInput 2 carries pen input (a tablet's stylus and
/// eraser) and touch, and on a server with XInput 2.4 (`gestures`) a
/// touchpad's pinch and swipe; XInput has no hold, and its smooth scrolling
/// has no phases. Every window starts
/// OS drag sessions over XDND. A window whose application draws the title bar
/// has no decorations, and the window manager moves and resizes it from its
/// regions (`_NET_WM_MOVERESIZE`, ADR-0286 §10); no window system draws
/// caption buttons around it.
#[must_use]
pub const fn x11(gestures: bool) -> InputCapabilities {
    let builder = InputCapabilities::builder()
        .pen(Native)
        .outgoing_drag(Native)
        .window_move(Native)
        .window_resize(Native);
    if gestures {
        builder
            .trackpad_gestures(Native)
            .touchpad_swipe(Native)
            .build()
    } else {
        builder.build()
    }
}

/// When an OS drag session can start on Win32, AppKit, X11, Wayland and Android: the
/// drag runs in its window and escalates when the pointer leaves
/// it (ADR-0211 §2). Win32 starts them through OLE, AppKit through a dragging session, X11 over XDND, Wayland
/// through `wl_data_device` and Android
/// through `startDragAndDrop` (ADR-0348).
pub const DESKTOP_DRAG_START: flui_platform::transfer::drag::OsDragStart =
    flui_platform::transfer::drag::OsDragStart::OnLeavingWindow;

/// When an OS drag session can start on iOS and iPadOS: as UIKit lifts the press, through
/// `UIDragInteraction` (ADR-0586 §1).
pub const IOS_DRAG_START: flui_platform::transfer::drag::OsDragStart =
    flui_platform::transfer::drag::OsDragStart::AtLift;

/// When an OS drag session can start on the web: at `dragstart`, with the
/// representations materialized, since the browser allows no lazy data
/// (ADR-0211 §11).
pub const WEB_DRAG_START: flui_platform::transfer::drag::OsDragStart =
    flui_platform::transfer::drag::OsDragStart::AtStart;

#[cfg(test)]
mod tests;
