//! What a window without a GPU device still shows: a picture that stopped following the
//! application, and the pointer input that aims at it (ADR-0602 §4).

use std::{cell::Cell, time::Duration};

use flui_interaction::binding::GestureBinding;
use flui_platform::{
    EventTime,
    input::pointer::{PanZoomPhase, PointerEvent, ScrollEvent, ScrollPhase},
};

use crate::frame_failure::DeviceRecovery;

/// A scroll with no packet for this long is over, as for a scroll latch
/// (`GestureSettings::phased_latch_idle`): a platform may begin the next one
/// without saying so.
const SCROLL_IDLE: Duration = Duration::from_secs(3);

/// The picture left on the screen when the device rebuild was given up, and what the user did
/// over it: the one owner of what a frozen window drops, during the freeze and after it.
#[derive(Debug, Default)]
pub(crate) struct FrozenPicture {
    /// From the give-up until the device returns or the renderer dies, also while a device the
    /// application asked for is awaited.
    frozen: Cell<bool>,
    /// The user acted since the renderer's owner last asked ([`Self::take_act`]).
    acted: Cell<bool>,
    /// The last packet of a scroll dropped here; the rest of that scroll is dropped too.
    cut_scroll: Cell<Option<EventTime>>,
    /// A pinch goes nowhere until one starts on a live picture: its transform is cumulative. (A
    /// swipe needs no word here: the binding opens one at its start alone.)
    cut_pan_zoom: Cell<bool>,
}

impl FrozenPicture {
    /// Follow where the rebuild of the device stands.
    pub(crate) fn follow(&self, recovery: Option<DeviceRecovery>) {
        match recovery {
            Some(DeviceRecovery::Abandoned { .. }) => {
                self.frozen.set(true);
                self.cut_pan_zoom.set(true);
            }
            None | Some(DeviceRecovery::Dead) => self.frozen.set(false),
            Some(_) => {}
        }
    }

    pub(crate) fn is_frozen(&self) -> bool {
        self.frozen.get()
    }

    /// Note that the user acted (a press, a key, text, an action of assistive technology), which
    /// the renderer's owner takes as the moment to try for another device (ADR-0602 §1).
    /// Answers whether the picture is frozen, so that a frame is wanted.
    pub(crate) fn note_act(&self) -> bool {
        let frozen = self.is_frozen();
        if frozen {
            self.acted.set(true);
        }
        frozen
    }

    /// Whether the user acted over a frozen picture since this was last asked.
    pub(crate) fn take_act(&self) -> bool {
        self.acted.take()
    }

    /// Whether `event` goes nowhere: it aims at a picture that no longer follows the
    /// application, or goes on with a gesture that did. The pointer leaving and its device going
    /// away aim at nothing, and end what hovered. A contact that begins here is refused in
    /// `gestures` to its end, past the return as well.
    pub(crate) fn drops(&self, event: &PointerEvent, gestures: &GestureBinding) -> bool {
        let frozen = self.is_frozen();
        match event {
            PointerEvent::Leave(_)
            | PointerEvent::DeviceAdded(_)
            | PointerEvent::DeviceRemoved(_) => false,
            PointerEvent::Scroll(scroll) => self.drops_scroll(scroll, frozen),
            PointerEvent::PanZoom(pinch) => cut(
                &self.cut_pan_zoom,
                frozen,
                pinch.phase == PanZoomPhase::Start,
            ),
            PointerEvent::Down(press) if frozen => {
                gestures.refuse_contact(press.pointer);
                true
            }
            // Its end is all that is left of it: kept, the refusals of taps on a dead screen pile up.
            PointerEvent::Up(release) if frozen => {
                gestures.end_refused_contact(release.pointer.id);
                true
            }
            PointerEvent::Cancel(cancel) if frozen => {
                gestures.end_refused_contact(cancel.pointer.id);
                true
            }
            _ => frozen,
        }
    }

    fn drops_scroll(&self, scroll: &ScrollEvent, frozen: bool) -> bool {
        // A wheel tick belongs to no gesture.
        let Some(phase) = scroll.phase else {
            return frozen;
        };
        let goes_on = self.cut_scroll.get().is_some_and(|last| {
            phase != ScrollPhase::Began && scroll.time.saturating_duration_since(last) < SCROLL_IDLE
        });
        let dropped = frozen || goes_on;
        self.cut_scroll.set(dropped.then_some(scroll.time));
        dropped
    }
}

/// Whether a packet of a gesture whose sessions are always started goes nowhere: `cut` holds from
/// the give-up until one `starts` on a live picture.
fn cut(cut: &Cell<bool>, frozen: bool, starts: bool) -> bool {
    if starts && !frozen {
        cut.set(false);
    }
    cut.get()
}
