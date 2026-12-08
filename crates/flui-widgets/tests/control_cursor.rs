//! The cursor a control on the interactive node shows (ADR-0322 §1, §2):
//! its `ControlCursor` while it can be operated, over the cursor of the
//! region behind it, and that region's cursor while it cannot.
//!
//! A host case: the scenario `Tester` reads no cursor, so these read the
//! headless window the host presents into.

use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    Cursor, CursorIcon, PointerButtons, PointerEvent, PointerKind, make_move_event_for_id,
};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::Alignment;
use flui_platform::PlatformInput;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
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

fn host(view: &(impl View + Clone + 'static)) -> HeadlessHost {
    let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
    host.attach(view).expect("the tree attaches");
    let _ = host.pump(Duration::from_millis(16));
    host
}

/// Move the mouse, with no button held, to `(x, y)`.
fn hover(host: &mut HeadlessHost, x: f64, y: f64) {
    let mouse = PointerId::try_from(1).expect("nonzero pointer id");
    let mut event = make_move_event_for_id(mouse, Offset::new(x, y), PointerKind::Mouse)
        .expect("a finite position");
    if let PointerEvent::Move(update) = &mut event {
        update.buttons = PointerButtons::NONE;
    }
    host.dispatch(PlatformInput::Pointer(event));
}

/// Each row mounts a control over a text region and hovers it.
///
/// Red-check: leave the cursor out of the mouse part (every row but the
/// deferring ones shows the text cursor), resolve it without the switch
/// (the disabled rows show the hand and the arrow), or build the part only for a reader
/// of `Hovered` (the row without a controller shows the text cursor).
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
        let mut host = host(&over_text(control(operable, cursor, states)));
        hover(&mut host, 80.0, 80.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(BEHIND),
            "{case}: beside the control"
        );
        hover(&mut host, 20.0, 20.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(shown),
            "{case}: over the control"
        );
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
    shown: SharedSignal<(bool, ControlCursor, bool)>,
}

impl StatefulView for Switched {
    type State = SwitchedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedState {
            shown: self.shown.clone(),
        }
    }
}

impl ViewState<Switched> for SwitchedState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.shown.bind(ctx);
    }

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
#[test]
fn a_rebuild_changes_the_cursor_over_the_control() {
    let shown = SharedSignal::new((true, HAND, true));
    let states = WidgetStatesController::default();
    let mut host = host(&Switched {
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
        let _ = host.pump(Duration::from_millis(16));
        // The pointer stays from the second step on: the frame after the
        // rebuild hits it again where it stands.
        if step == 0 {
            hover(&mut host, 20.0, 20.0);
        }
        assert_eq!(host.window().cursor(), Cursor::Icon(cursor), "{case}");
        assert_eq!(
            states.value().contains(WidgetStates::HOVERED),
            hovered,
            "{case}: hovered"
        );
    }
}
