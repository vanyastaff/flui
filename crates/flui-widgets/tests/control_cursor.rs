//! The cursor a control on the interactive node shows (ADR-0322 §1, §2):
//! its `ControlCursor` while it can be operated, over the cursor of the
//! region behind it, and that region's cursor while it cannot.

use flui_interaction::events::{Cursor, CursorIcon};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::Alignment;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::__private::node::{ControlCursor, ControlTap, InteractiveNode};
use flui_widgets::{Align, MouseRegion, SizedBox, WidgetStates, WidgetStatesController};

/// The cursor the window shows behind the control: deferring to it shows
/// this, not the arrow the window starts with.
const BEHIND: CursorIcon = CursorIcon::Text;

/// A cursor that differs from the arrow and from [`BEHIND`].
const HAND: ControlCursor = ControlCursor::new(Some(CursorIcon::Pointer));

/// A 40 by 40 control at the top left, inside a region that asks for
/// [`BEHIND`] over the whole window.
fn over_text(node: InteractiveNode) -> MouseRegion {
    MouseRegion::new()
        .cursor(BEHIND)
        .child(Align::new(Alignment::TOP_LEFT).child(node))
}

fn control(operable: bool, cursor: Option<ControlCursor>, states: bool) -> InteractiveNode {
    // Opaque, as a well is: a box with no child is not hit by itself.
    let mut node = InteractiveNode::new(SizedBox::new(40.0, 40.0))
        .behavior(HitTestBehavior::Opaque)
        .enabled(operable);
    if operable {
        node = node.tap(ControlTap::new().on_tap(|_ctx| {}));
    }
    if let Some(cursor) = cursor {
        node = node.cursor(cursor);
    }
    if states {
        node = node.states(WidgetStatesController::default());
    }
    node
}

fn mount(view: impl IntoView) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(100, 100)))
}

/// Move the mouse, with no button held, to `(x, y)`.
fn hover(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)))
            .build(),
    );
}

/// Each row mounts a control over a text region and hovers it.
///
/// Red-check: leave the cursor out of the mouse part (every row but the
/// deferring ones shows the text cursor), resolve it without the switch
/// (the disabled rows show the hand and the arrow), or build the part only for a reader
/// of `Hovered` (the row without a controller shows the text cursor).
/// ```diff
/// src/interaction/node.rs
/// -                .cursor_request(cursor.clone())
/// +                .cursor_request(CursorRequest::Defer)
/// ```
/// ```diff
/// src/interaction/node.rs
/// -        let cursor = view.cursor_request();
/// +        let cursor = view.cursor.map_or(CursorRequest::Defer, |cursor| cursor.request(true));
/// ```
/// ```diff
/// src/interaction/node.rs
/// -        let wants_part = hover.is_some() || cursor != CursorRequest::Defer;
/// +        let wants_part = hover.is_some();
/// ```
#[test]
fn a_control_shows_the_cursor_it_gives_for_whether_it_can_be_operated() {
    let rows = [
        ("no cursor", true, None, true, BEHIND),
        (
            "operable, hovered",
            true,
            Some(HAND),
            true,
            CursorIcon::Pointer,
        ),
        (
            "operable, no controller",
            true,
            Some(HAND),
            false,
            CursorIcon::Pointer,
        ),
        ("disabled", false, Some(HAND), true, BEHIND),
        ("disabled, no controller", false, Some(HAND), false, BEHIND),
        // Off the web, a well shows the arrow and a Cupertino button the
        // cursor behind it.
        (
            "adaptive clickable",
            true,
            Some(ControlCursor::ADAPTIVE_CLICKABLE),
            true,
            CursorIcon::Default,
        ),
        (
            "adaptive clickable, disabled",
            false,
            Some(ControlCursor::ADAPTIVE_CLICKABLE),
            true,
            BEHIND,
        ),
        (
            "clickable on the web",
            true,
            Some(ControlCursor::CLICKABLE_ON_THE_WEB),
            true,
            BEHIND,
        ),
    ];
    for (case, operable, cursor, states, shown) in rows {
        let mut t = mount(over_text(control(operable, cursor, states)));
        hover(&mut t, 80.0, 80.0);
        assert_eq!(
            t.platform().cursor(),
            Cursor::Icon(BEHIND),
            "{case}: beside the control"
        );
        hover(&mut t, 20.0, 20.0);
        assert_eq!(
            t.platform().cursor(),
            Cursor::Icon(shown),
            "{case}: over the control"
        );
        t.finish();
    }
}

/// A control its test turns off and on and gives another cursor, writing
/// to one controller.
#[derive(Clone, StatefulView)]
struct Switched {
    shown: SharedSignal<(bool, ControlCursor, bool)>,
    states: WidgetStatesController,
}

struct SwitchedState {
    shown: Signal<(bool, ControlCursor, bool)>,
}

impl StatefulView for Switched {
    type State = SwitchedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Switched> for SwitchedState {
    fn build(&self, view: &Switched, ctx: &dyn BuildContext) -> impl IntoView {
        let (operable, cursor, writes) = self.shown.get(ctx);
        let node = control(operable, Some(cursor), false);
        // A control that stops writing its states keeps its cursor.
        over_text(if writes {
            node.states(view.states.clone())
        } else {
            node
        })
    }
}

/// A rebuild under a still pointer changes the cursor at the next frame's
/// hit: a switch that turns, and a cursor that changes on a control whose
/// mouse part keeps the callbacks it registered for the same controller.
/// The control hovers again after each, including after a time in which it
/// wrote its states to no controller and kept only its cursor.
///
/// Red-check: skip the cursor where the part's callbacks already write to
/// the controller, and the control given the adaptive cursor keeps the
/// hand; keep the target of a part with no reader of `Hovered`, and the
/// control writing its states again sees no enter.
/// ```diff
/// src/interaction/node.rs
/// -                Some(part.clone().with_cursor(cursor))
/// +                Some(part.clone())
/// ```
/// ```diff
/// src/interaction/node.rs
/// -                let kept = shown.filter(|_| hover.is_some());
/// +                let kept = shown;
/// ```
#[test]
fn a_rebuild_changes_the_cursor_over_the_control() {
    let shown = SharedSignal::new((true, HAND, true));
    let states = WidgetStatesController::default();
    let mut t = mount(Switched {
        shown: shown.clone(),
        states: states.clone(),
    });
    let steps = [
        ("enabled", (true, HAND, true), CursorIcon::Pointer, true),
        (
            "given another cursor",
            (true, ControlCursor::ADAPTIVE_CLICKABLE, true),
            CursorIcon::Default,
            true,
        ),
        ("disabled", (false, HAND, true), BEHIND, false),
        (
            "enabled again",
            (true, HAND, true),
            CursorIcon::Pointer,
            true,
        ),
        (
            "writing no states",
            (true, HAND, false),
            CursorIcon::Pointer,
            false,
        ),
        (
            "writing them again",
            (true, HAND, true),
            CursorIcon::Pointer,
            true,
        ),
    ];
    for (step, (case, value, cursor, hovered)) in steps.into_iter().enumerate() {
        shown.set(value);
        t.pump();
        // The pointer stays from the second step on: the frame after the
        // rebuild hits it again where it stands.
        if step == 0 {
            hover(&mut t, 20.0, 20.0);
        }
        assert_eq!(t.platform().cursor(), Cursor::Icon(cursor), "{case}");
        assert_eq!(
            states.value().contains(WidgetStates::HOVERED),
            hovered,
            "{case}: hovered"
        );
    }
    t.finish();
}
