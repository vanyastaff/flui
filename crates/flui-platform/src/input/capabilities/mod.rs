//! What a backend's input path can deliver in this session, for the capabilities that have no
//! handle of their own (ADR-0213).
//!
//! Unstable: the SDK and the facade re-export this module's types only behind their additive
//! `unstable-input` feature, until every backend passes its conformance rows (ADR-0213 §5).
//! This crate always builds them, so Cargo's feature unification cannot change them.

mod kind_set;

pub use kind_set::PointerKindSet;

use crate::Availability;
use crate::input::regions::InputRegionKind;

/// The input capabilities of one surface's backend that no handle answers for: pen input,
/// precise (phased) scrolling, trackpad pinch and rotate, touchpad holds and swipes, each kind of input region and outgoing drags,
/// with the kinds of pointer device attached now.
///
/// Haptics and IME answer through their own handles
/// ([`PlatformWindow::haptics`](crate::PlatformWindow::haptics),
/// [`PlatformWindow::text_input`](crate::PlatformWindow::text_input)), so nothing is reported
/// twice. A window receives its first value as the first
/// [`PlatformInput::Capabilities`](crate::PlatformInput::Capabilities) after its input
/// callback is installed, and every change after that as another one, in order with the input
/// around it.
///
/// The fields are private so that adding a capability is not a breaking change; a backend
/// builds a value with [`InputCapabilities::builder`]. A struct literal does not compile
/// outside this crate:
///
/// `tests/compile_fail/input_capabilities_is_not_a_literal.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// The builder is the way in:
///
/// ```
/// use flui_platform::Availability;
/// use flui_platform::input::capabilities::InputCapabilities;
/// use flui_platform::input::capabilities::PointerKindSet;
///
/// let capabilities = InputCapabilities::builder()
///     .pen(Availability::Native)
///     .precise_scroll(Availability::Native)
///     .present(PointerKindSet::MOUSE)
///     .build();
/// assert_eq!(capabilities.pen(), Availability::Native);
/// assert!(!capabilities.present().contains(PointerKindSet::PEN)); // implemented, none attached
/// assert_eq!(capabilities.outgoing_drag(), Availability::Unavailable); // not stated
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InputCapabilities {
    pen: Availability,
    precise_scroll: Availability,
    trackpad_gestures: Availability,
    touchpad_hold: Availability,
    touchpad_swipe: Availability,
    system_gesture_exclusion: Availability,
    window_move: Availability,
    window_resize: Availability,
    caption_buttons: Availability,
    first_click: Availability,
    native_views: Availability,
    outgoing_drag: Availability,
    present: PointerKindSet,
}

impl InputCapabilities {
    /// Nothing available and no device attached: what a backend reports for a surface with no
    /// input path.
    pub const UNAVAILABLE: Self = Self {
        pen: Availability::Unavailable,
        precise_scroll: Availability::Unavailable,
        trackpad_gestures: Availability::Unavailable,
        touchpad_hold: Availability::Unavailable,
        touchpad_swipe: Availability::Unavailable,
        system_gesture_exclusion: Availability::Unavailable,
        window_move: Availability::Unavailable,
        window_resize: Availability::Unavailable,
        caption_buttons: Availability::Unavailable,
        first_click: Availability::Unavailable,
        native_views: Availability::Unavailable,
        outgoing_drag: Availability::Unavailable,
        present: PointerKindSet::empty(),
    };

    /// A builder starting from [`UNAVAILABLE`](Self::UNAVAILABLE).
    pub const fn builder() -> InputCapabilitiesBuilder {
        InputCapabilitiesBuilder(Self::UNAVAILABLE)
    }

    /// A builder starting from this value, so a change to one capability
    /// keeps every other.
    pub const fn to_builder(self) -> InputCapabilitiesBuilder {
        InputCapabilitiesBuilder(self)
    }

    /// Pen input: pressure, angles, hover and the eraser.
    #[must_use]
    pub const fn pen(&self) -> Availability {
        self.pen
    }

    /// Precise scrolling with gesture and momentum phases
    /// ([`ScrollPhase`](crate::input::pointer::ScrollPhase)), not only wheel detents.
    #[must_use]
    pub const fn precise_scroll(&self) -> Availability {
        self.precise_scroll
    }

    /// Trackpad pinch and rotate, delivered as [`PanZoom`](crate::input::pointer::PointerEvent::PanZoom).
    #[must_use]
    pub const fn trackpad_gestures(&self) -> Availability {
        self.trackpad_gestures
    }

    /// Fingers resting on a touchpad, delivered as
    /// [`TouchpadHold`](crate::input::pointer::PointerEvent::TouchpadHold): where it is unavailable,
    /// nothing stops a fling but a new scroll or a press.
    #[must_use]
    pub const fn touchpad_hold(&self) -> Availability {
        self.touchpad_hold
    }

    /// A swipe of three fingers or more, delivered as
    /// [`TouchpadSwipe`](crate::input::pointer::PointerEvent::TouchpadSwipe). Where it is unavailable
    /// the OS keeps such swipes for itself, or reports none.
    #[must_use]
    pub const fn touchpad_swipe(&self) -> Availability {
        self.touchpad_swipe
    }

    /// Whether the presses on a native view's own part of the window go to the view
    /// ([`InputRegionKind::NativeView`]), of any view.
    #[must_use]
    pub const fn native_views(&self) -> Availability {
        self.native_views
    }

    /// Whether the OS honours `kind` regions: [`PlatformWindow::set_input_regions`](crate::PlatformWindow::set_input_regions)
    /// hands it the regions of the kinds available here and drops the rest. A
    /// [`WindowContent`](InputRegionKind::WindowContent) region takes its availability from
    /// the move and resize regions it is cut out of: it is honoured where either is. A
    /// [`FirstClick`](InputRegionKind::FirstClick) region is honoured where the host reads
    /// the regions to decide whether the click that activates a window is delivered, and
    /// marks that press (AppKit); elsewhere FLUI delivers the activating click unmarked and
    /// the region changes nothing.
    #[must_use]
    pub const fn input_region(&self, kind: InputRegionKind) -> Availability {
        match kind {
            InputRegionKind::FirstClick => self.first_click,
            InputRegionKind::NativeView(_) => self.native_views,
            InputRegionKind::SystemGestureExclusion => self.system_gesture_exclusion,
            InputRegionKind::WindowMove => self.window_move,
            InputRegionKind::WindowResize(_) => self.window_resize,
            InputRegionKind::CaptionButton(_) => self.caption_buttons,
            InputRegionKind::WindowContent => {
                if self.window_move.is_available() {
                    self.window_move
                } else {
                    self.window_resize
                }
            }
        }
    }

    /// Whether the OS honours input regions of any kind: where it honours none,
    /// [`PlatformWindow::set_input_regions`](crate::PlatformWindow::set_input_regions) is
    /// [`Unsupported`](crate::Unsupported).
    #[must_use]
    pub const fn honours_input_regions(&self) -> bool {
        self.system_gesture_exclusion.is_available()
            || self.window_move.is_available()
            || self.window_resize.is_available()
            || self.caption_buttons.is_available()
            || self.first_click.is_available()
            || self.native_views.is_available()
    }

    /// Starting a drag that leaves the application for the OS. This is the one authoritative
    /// answer; `DragError::Unsupported` (ADR-0211) is the matching error. It is the backend's
    /// answer, not every contact's: where the OS session follows the mouse alone (Win32's
    /// `DoDragDrop`), a pen or touch drag is still refused `Unsupported` at its start and stays
    /// in its window.
    #[must_use]
    pub const fn outgoing_drag(&self) -> Availability {
        self.outgoing_drag
    }

    /// The kinds of pointer device attached now.
    #[must_use]
    pub const fn present(&self) -> PointerKindSet {
        self.present
    }

    /// This value with `present` attached devices, its availabilities unchanged: how a backend
    /// reports a device arriving or leaving.
    #[must_use]
    pub const fn with_present(self, present: PointerKindSet) -> Self {
        Self { present, ..self }
    }
}

impl Default for InputCapabilities {
    fn default() -> Self {
        Self::UNAVAILABLE
    }
}

/// Builds an [`InputCapabilities`]; every capability left unset is
/// [`Availability::Unavailable`] and no device is present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub struct InputCapabilitiesBuilder(InputCapabilities);

impl InputCapabilitiesBuilder {
    /// Pen input.
    pub const fn pen(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            pen: availability,
            ..self.0
        })
    }

    /// Precise phased scrolling.
    pub const fn precise_scroll(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            precise_scroll: availability,
            ..self.0
        })
    }

    /// Trackpad pinch and rotate.
    pub const fn trackpad_gestures(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            trackpad_gestures: availability,
            ..self.0
        })
    }

    /// Fingers resting on a touchpad.
    pub const fn touchpad_hold(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            touchpad_hold: availability,
            ..self.0
        })
    }

    /// Swipes of three fingers or more.
    pub const fn touchpad_swipe(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            touchpad_swipe: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::SystemGestureExclusion`] regions.
    pub const fn system_gesture_exclusion(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            system_gesture_exclusion: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::WindowMove`] regions.
    pub const fn window_move(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            window_move: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::WindowResize`] regions, from every edge.
    pub const fn window_resize(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            window_resize: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::CaptionButton`] regions, of every button.
    pub const fn caption_buttons(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            caption_buttons: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::FirstClick`] regions.
    pub const fn first_click(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            first_click: availability,
            ..self.0
        })
    }

    /// [`InputRegionKind::NativeView`] regions, of every view.
    pub const fn native_views(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            native_views: availability,
            ..self.0
        })
    }

    /// Outgoing drags to the OS.
    pub const fn outgoing_drag(self, availability: Availability) -> Self {
        Self(InputCapabilities {
            outgoing_drag: availability,
            ..self.0
        })
    }

    /// The device kinds attached now.
    pub const fn present(self, present: PointerKindSet) -> Self {
        Self(InputCapabilities { present, ..self.0 })
    }

    /// The value built.
    #[must_use]
    pub const fn build(self) -> InputCapabilities {
        self.0
    }
}
