//! Which surface of a window an agent's pointer is on (ADR-0536 §6).
//!
//! An agent aims at points of the window's content, a popup's page past the edge among them, and a
//! system reports a pointer to the surface under it, in that surface's coordinates. So injected
//! input is sent where the system would have: to the popup whose page is shown at its point, and a
//! contact to the surface it began on until it ends.

use flui_foundation::PopupId;
use flui_foundation::geometry::Offset;
use flui_interaction::events::PointerEventExt;
use flui_interaction::ids::{InputSurface, PointerId};
use flui_platform::PlatformInput;
use flui_platform::input::pointer::{PointerEvent, PointerKind, PointerSignal};
use smallvec::SmallVec;

/// How many pointers are remembered. One that hovers is forgotten for a newer one, and is then not told
/// that it left.
const POINTERS: usize = 16;

/// A popup and the corner of its page in the window; `None` for the window itself.
type On = Option<(PopupId, Offset)>;

/// Where the pointers of a window's agent are: those in a contact, and those that hover.
#[derive(Debug, Default)]
pub(super) struct AgentSurfaces {
    pointers: SmallVec<[Place; 1]>,
}

#[derive(Debug, Clone, Copy)]
struct Place {
    pointer: PointerId,
    on: On,
    /// Its contact is down: it stays on the surface wherever it moves.
    pressed: bool,
}

/// An input and the surface that reports it.
pub(super) type Reported = (InputSurface, PlatformInput);

impl AgentSurfaces {
    /// `input`, aimed at a point of the window, as the surfaces of the window report it:
    /// `popup_at` answers the popup shown at a point and the corner of its page. A pointer that
    /// goes from one surface to another leaves the first.
    pub(super) fn report(
        &mut self,
        input: PlatformInput,
        popup_at: impl FnOnce(Offset) -> On,
    ) -> SmallVec<[Reported; 2]> {
        let mut reported = SmallVec::new();
        let PlatformInput::Pointer(event) = &input else {
            reported.push((InputSurface::Window, input));
            return reported;
        };
        let Some(source) = event.pointer_source() else {
            reported.push((InputSurface::Window, input));
            return reported;
        };
        let at = self.pointers.iter().position(|at| at.pointer == source.id);
        let before = at.map(|at| self.pointers.remove(at));
        let on = match (before, event.position()) {
            (Some(before), _) if before.pressed => before.on,
            (_, Some(position)) => popup_at(position),
            (before, None) => before.and_then(|before| before.on),
        };
        let surface = |on: On| {
            on.map_or(InputSurface::Window, |(popup, _)| {
                InputSurface::Popup(popup)
            })
        };
        if let Some(left) = before.map(|before| surface(before.on))
            && left != surface(on)
            && let Some(time) = event.time()
        {
            let leave = PointerEvent::Leave(PointerSignal::new(source, time));
            reported.push((left, PlatformInput::Pointer(leave)));
        }
        let pressed = match event {
            PointerEvent::Down(_) => true,
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => false,
            _ => before.is_some_and(|before| before.pressed),
        };
        // A finger that is lifted is nowhere; a mouse or a pen hovers on.
        let gone = matches!(event, PointerEvent::Leave(_) | PointerEvent::Cancel(_))
            || (matches!(event, PointerEvent::Up(_)) && source.kind == PointerKind::Touch);
        if pressed || !gone {
            if self.pointers.len() == POINTERS {
                let hovers = self.pointers.iter().position(|at| !at.pressed);
                self.pointers.remove(hovers.unwrap_or(0));
            }
            self.pointers.push(Place {
                pointer: source.id,
                on,
                pressed,
            });
        }
        reported.push(match on {
            None => (InputSurface::Window, input),
            Some((popup, corner)) => match event.relative_to(corner) {
                Some(event) => (InputSurface::Popup(popup), PlatformInput::Pointer(event)),
                // A point with no value on the popup's surface has none in the window either.
                None => return reported,
            },
        });
        reported
    }
}
