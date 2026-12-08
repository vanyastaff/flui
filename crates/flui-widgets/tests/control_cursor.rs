//! The cursor a control on the interactive node shows (ADR-0322 §1): the one
//! its `ControlCursor` gives for whether the control can be operated, over
//! the cursor of the region beneath it.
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

/// The cursor the window shows beneath the control: deferring to it shows
/// this, not the arrow the window starts with.
const BENEATH: CursorIcon = CursorIcon::Text;

/// A cursor whose two halves differ from each other, from the arrow and
/// from [`BENEATH`].
const DISTINCT: ControlCursor =
    ControlCursor::new(Some(CursorIcon::Pointer), Some(CursorIcon::NotAllowed));

/// A 40 by 40 control at the top left, inside a region that asks for
/// [`BENEATH`] over the whole window.
fn over_text(node: InteractiveNode) -> MouseRegion {
    MouseRegion::new()
        .cursor(BENEATH)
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
/// (the disabled row shows the hand), or build the part only for a reader
/// of `Hovered` (the row without a controller shows the text cursor).
#[test]
fn a_control_shows_the_cursor_it_gives_for_whether_it_can_be_operated() {
    let rows = [
        ("no cursor", true, None, true, BENEATH),
        (
            "operable, hovered",
            true,
            Some(DISTINCT),
            true,
            CursorIcon::Pointer,
        ),
        (
            "operable, no controller",
            true,
            Some(DISTINCT),
            false,
            CursorIcon::Pointer,
        ),
        (
            "disabled",
            false,
            Some(DISTINCT),
            true,
            CursorIcon::NotAllowed,
        ),
        (
            "disabled, no controller",
            false,
            Some(DISTINCT),
            false,
            CursorIcon::NotAllowed,
        ),
        // Off the web, a well shows the arrow and a Cupertino button the
        // cursor beneath it.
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
            CursorIcon::Default,
        ),
        (
            "clickable on the web",
            true,
            Some(ControlCursor::CLICKABLE_ON_THE_WEB),
            true,
            BENEATH,
        ),
    ];
    for (case, operable, cursor, states, shown) in rows {
        let mut host = host(&over_text(control(operable, cursor, states)));
        hover(&mut host, 80.0, 80.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(BENEATH),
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
    shown: SharedSignal<(bool, ControlCursor)>,
    states: WidgetStatesController,
}

struct SwitchedState {
    shown: SharedSignal<(bool, ControlCursor)>,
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
        let (operable, cursor) = self.shown.get(ctx);
        over_text(control(operable, Some(cursor), false).states(view.states.clone()))
    }
}

/// A rebuild under a hovering pointer changes the cursor at that build:
/// a switch that turns, and a cursor that changes on a control whose mouse
/// part keeps the callbacks it registered for the same controller. The
/// control still hovers after each.
///
/// Red-check: skip the cursor where the part's callbacks already write to
/// the controller, and the control given the adaptive cursor keeps the
/// hand.
#[test]
fn a_rebuild_changes_the_cursor_over_the_control() {
    let shown = SharedSignal::new((true, DISTINCT));
    let states = WidgetStatesController::default();
    let mut host = host(&Switched {
        shown: shown.clone(),
        states: states.clone(),
    });
    let steps = [
        ("enabled", (true, DISTINCT), CursorIcon::Pointer, true),
        (
            "given another cursor",
            (true, ControlCursor::ADAPTIVE_CLICKABLE),
            CursorIcon::Default,
            true,
        ),
        ("disabled", (false, DISTINCT), CursorIcon::NotAllowed, false),
        ("enabled again", (true, DISTINCT), CursorIcon::Pointer, true),
    ];
    for (step, (case, value, cursor, hovered)) in steps.into_iter().enumerate() {
        shown.set(value);
        let _ = host.pump(Duration::from_millis(16));
        // A move of its own each step, so the cursor is read again.
        hover(&mut host, 20.0 + step as f64, 20.0);
        assert_eq!(host.window().cursor(), Cursor::Icon(cursor), "{case}");
        assert_eq!(
            states.value().contains(WidgetStates::HOVERED),
            hovered,
            "{case}: hovered"
        );
    }
}
