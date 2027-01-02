//! Which surface of a window an agent's pointer is on (ADR-0536 §6).
//!
//! An agent aims at points of the window's content, a popup's page past the edge among them, and a
//! system reports a pointer to the surface under it, in that surface's coordinates. So injected
//! input is sent where the system would have: to the popup whose page is shown at its point, and a
//! contact or a gesture to the surface it began on until it ends.

use flui_foundation::PopupId;
use flui_foundation::geometry::Offset;
use flui_interaction::events::PointerEventExt;
use flui_interaction::ids::{InputSurface, PointerId};
use flui_platform::PlatformInput;
use flui_platform::input::pointer::{
    PanZoomPhase, PointerEvent, PointerKind, PointerSignal, PointerSource, ScrollPhase,
};
use smallvec::SmallVec;

/// The popup a pointer is on; `None` for the window itself.
type On = Option<PopupId>;

/// Where the pointers of a window's agent are.
#[derive(Debug, Default)]
pub(super) struct AgentSurfaces {
    /// The contacts and gestures under way, and the corner the popup's page had last: a page that
    /// left the tree has none. What a lease holds bounds them.
    begun_gestures: SmallVec<[BegunGesture; 1]>,
    /// The surface the agent's cursor is on, once it was somewhere. The agent is one device, and
    /// its mice and pens one cursor, as a system's are. With the source it was moved by, whose hover ends.
    cursor: Option<(On, PointerSource)>,
}

#[derive(Debug, Clone, Copy)]
struct BegunGesture {
    pointer: PointerId,
    course: Course,
    on: On,
    corner: Offset,
}

/// What of a pointer goes on from event to event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Course {
    Contact,
    Scroll,
    PanZoom,
}

/// Where an event is in its [`Course`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Begins,
    GoesOn,
    Ends,
}

/// Which surface an event is for.
pub(super) enum Aim {
    /// The one shown at a point of the window.
    At(Offset),
    /// This one, whose page had its corner at the point last.
    On(On, Offset),
}

/// An input and the surface that reports it.
pub(super) type Reported = (InputSurface, PlatformInput);

impl AgentSurfaces {
    /// Which surface `event` is for: the one its contact or gesture began on, else the one at its
    /// point, else the one the cursor is on.
    pub(super) fn aim(&self, event: &PointerEvent) -> Aim {
        if let Some((course, step)) = course_of(event)
            && step != Step::Begins
            && let Some(at) = self.position(event, course)
        {
            let begun_gesture = self.begun_gestures[at];
            return Aim::On(begun_gesture.on, begun_gesture.corner);
        }
        match event.position() {
            Some(position) => Aim::At(position),
            None => Aim::On(self.cursor.and_then(|(on, _)| on), Offset::ZERO),
        }
    }

    /// `event`, aimed at a point of the window, as the window's surfaces report it, where `on` is
    /// the popup [`aim`](Self::aim) led to and the corner of its page. A cursor that goes from one
    /// surface to another leaves the first.
    pub(super) fn report(
        &mut self,
        event: &PointerEvent,
        on: Option<(PopupId, Offset)>,
    ) -> SmallVec<[Reported; 2]> {
        let mut reported = SmallVec::new();
        let popup = on.map(|(popup, _)| popup);
        if let (Some((course, step)), Some(pointer)) = (course_of(event), event.pointer_id()) {
            let at = self.position(event, course);
            let began = at.map(|at| self.begun_gestures.remove(at)).is_some();
            let opens = match step {
                Step::Begins => true,
                // A pointer moves with no contact as well. A gesture that goes on with none open opens it,
                // as the binding that latches it does.
                Step::GoesOn => began || course != Course::Contact,
                Step::Ends => false,
            };
            if opens {
                self.begun_gestures.push(BegunGesture {
                    pointer,
                    course,
                    on: popup,
                    corner: on.map_or(Offset::ZERO, |(_, corner)| corner),
                });
            }
        }
        if let Some(source) = event.pointer_source()
            && moves_cursor(event)
            && source.kind != PointerKind::Touch
        {
            let before = self.cursor.replace((popup, source));
            if let (Some((before, left_by)), Some(time)) = (before, event.time())
                && before != popup
            {
                let leave = PointerEvent::Leave(PointerSignal::new(left_by, time));
                reported.push((surface_of(before), PlatformInput::Pointer(leave)));
            }
        }
        if matches!(event, PointerEvent::Leave(_)) {
            self.cursor = None;
        }
        let event = match on {
            None => Some(event.clone()),
            // No agent's point is so far that it has none on the page.
            Some((_, corner)) => event.relative_to(corner),
        };
        reported.extend(event.map(|event| (surface_of(popup), PlatformInput::Pointer(event))));
        reported
    }

    fn position(&self, event: &PointerEvent, course: Course) -> Option<usize> {
        let pointer = event.pointer_id()?;
        self.begun_gestures.iter().position(|begun_gesture| {
            (begun_gesture.pointer, begun_gesture.course) == (pointer, course)
        })
    }
}

fn surface_of(on: On) -> InputSurface {
    on.map_or(InputSurface::Window, InputSurface::Popup)
}

/// Whether `event` says where the cursor is. A wheel turns what is under a point and moves nothing
/// there, and a cancel takes back a press and not the cursor.
fn moves_cursor(event: &PointerEvent) -> bool {
    matches!(
        event,
        PointerEvent::Enter(_)
            | PointerEvent::Move(_)
            | PointerEvent::Down(_)
            | PointerEvent::ButtonChange(_)
            | PointerEvent::Up(_)
    )
}

/// What of its pointer `event` belongs to; `None` for one that is whole.
fn course_of(event: &PointerEvent) -> Option<(Course, Step)> {
    Some(match event {
        PointerEvent::Down(_) => (Course::Contact, Step::Begins),
        PointerEvent::Move(_) | PointerEvent::ButtonChange(_) => (Course::Contact, Step::GoesOn),
        PointerEvent::Up(_) | PointerEvent::Cancel(_) => (Course::Contact, Step::Ends),
        PointerEvent::Scroll(scroll) => (
            Course::Scroll,
            match scroll.phase? {
                ScrollPhase::Began | ScrollPhase::MomentumBegan => Step::Begins,
                ScrollPhase::Ended | ScrollPhase::Cancelled | ScrollPhase::MomentumEnded => {
                    Step::Ends
                }
                _ => Step::GoesOn,
            },
        ),
        PointerEvent::PanZoom(gesture) => (
            Course::PanZoom,
            match gesture.phase {
                PanZoomPhase::Start => Step::Begins,
                PanZoomPhase::End | PanZoomPhase::Cancelled => Step::Ends,
                _ => Step::GoesOn,
            },
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use flui_foundation::IdMint;
    use flui_foundation::geometry::Point;
    use flui_interaction::events::make_move_event_for_id;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::{PanZoomEvent, PanZoomTransform, PointerPosition};

    use super::*;

    /// The pointer that leaves a surface is the one that was there, not the one that goes on
    /// elsewhere; and a pan-zoom stays on the popup it began on as its focal point leaves the page.
    ///
    /// Red-check: leave as the pointer that moved; keep no course for a pan-zoom.
    /// ```diff
    /// src/ui_runtime/agent_surfaces.rs
    /// -                let leave = PointerEvent::Leave(PointerSignal::new(left_by, time));
    /// +                let leave = PointerEvent::Leave(PointerSignal::new(source, time));
    /// ```
    /// ```diff
    /// src/ui_runtime/agent_surfaces.rs
    /// -            if opens {
    /// +            if opens && course != Course::PanZoom {
    /// ```
    #[test]
    fn what_was_on_a_surface_leaves_it_or_stays() {
        let popup = IdMint::<PopupId>::new().next().expect("an id");
        let page = Some((popup, Offset::new(20.0, 100.0)));
        let mut surfaces = AgentSurfaces::default();
        let [first, second] =
            [1, 2].map(|id| PointerId::new(std::num::NonZeroU64::new(id).expect("not zero")));
        let moved = |pointer| {
            make_move_event_for_id(pointer, Offset::new(30.0, 110.0), PointerKind::Mouse)
                .expect("finite")
        };
        let _ = surfaces.report(&moved(first), None);
        let reported = surfaces.report(&moved(second), page);
        let [(left, PlatformInput::Pointer(leave)), _] = &reported[..] else {
            panic!("a leave and a move: {reported:?}");
        };
        assert_eq!(*left, InputSurface::Window);
        assert!(matches!(leave, PointerEvent::Leave(_)));
        assert_eq!(leave.pointer_id(), Some(first));

        let gesture = |x, y, phase| {
            PointerEvent::PanZoom(PanZoomEvent::new(
                PointerSource::new(first, PointerKind::Trackpad),
                EventTime::from_nanos(0),
                PointerPosition::try_new(Point::new(x, y)).expect("finite"),
                phase,
            ))
        };
        let update = PanZoomPhase::Update(PanZoomTransform::IDENTITY);
        let _ = surfaces.report(&gesture(30.0, 110.0, PanZoomPhase::Start), page);
        for phase in [update, PanZoomPhase::End] {
            let event = gesture(300.0, 10.0, phase);
            let Aim::On(on, _) = surfaces.aim(&event) else {
                panic!("aimed at the point of {event:?}");
            };
            assert_eq!(on, Some(popup));
            let _ = surfaces.report(&event, page);
        }
        let after = surfaces.aim(&gesture(300.0, 10.0, update));
        assert!(matches!(after, Aim::At(_)), "the gesture ended");
    }
}
