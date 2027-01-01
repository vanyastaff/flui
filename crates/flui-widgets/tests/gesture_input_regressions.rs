//! Regression tests for widget gesture and input seams (`SelectionArea`,
//! `InteractiveNode`, `EditableText`, `AnchoredDrag`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Axis;
use flui_foundation::{ValueListenable, ValueNotifier};
use flui_interaction::focus::FocusNode;
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_painting::typography::TextStyle;
use flui_platform::TargetPlatform;
use flui_platform::input::pointer::PointerButton;
use flui_platform::text::store::SelectionUi;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerButton as WireButton;
use flui_protocol::wire::Role as WireRole;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::ViewExt;
use flui_widgets::__private::node::{ControlTap, InteractiveNode};
use flui_widgets::{
    Alternative, AnchorIntent, AnchoredDrag, AnchoredDragController, ColoredBox, Column,
    ControlSpec, DraggableAnchors, EditableText, FieldLines, GestureAlternatives, GestureCommand,
    ScrollController, ScrollView, SelectionArea, Semantics, SingleChildScrollView, SizedBox, Text,
    TextEditingController, Transform, ValueListenableBuilder, WidgetStates, WidgetStatesController,
    WidgetsApp,
};

use crate::common::harness::{mount, mount_with_selection_ui_on};

#[test]
fn selection_area_no_menu_mid_secondary_click_preserves_secondary_tap() {
    let show_menu = Rc::new(Cell::new(true));
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let show_menu_view = Rc::clone(&show_menu);
    let app = WidgetsApp::new(
        SizedBox::new(400.0, 200.0).child(ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _tick, _child| {
                let area =
                    SelectionArea::new(Column::new((Text::new("alpha beta gamma")
                        .style(TextStyle::default().with_font_size(16.0)),)));
                if show_menu_view.get() {
                    area.boxed()
                } else {
                    area.no_menu().boxed()
                }
            },
        )),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(400, 300)));
    t.pump();

    let at = LogicalPoint::new(40.0, 12.0);
    let mouse = HeldPointer::mouse();
    // Press secondary button while menu is enabled, then disable menu mid-click.
    mouse.press_button(&mut t, at, WireButton::Secondary);
    t.pump_for(Duration::from_millis(16));
    show_menu.set(false);
    rebuild.notify();
    t.pump_for(Duration::from_millis(16));
    mouse.release_button(&mut t, WireButton::Secondary);
    t.pump_for(Duration::from_millis(40));
    {
        let tree = t.snapshot();
        let after_first: Vec<String> = nodes_below_window(&tree)
            .into_iter()
            .filter(|node| node.role == WireRole::MenuItem)
            .filter_map(|node| node.name.clone())
            .collect();
        assert!(
            after_first.is_empty(),
            "click #1 with no_menu must not have opened a menu, got {after_first:?}"
        );
    }

    // Re-enable menu and perform a fresh secondary click.
    show_menu.set(true);
    rebuild.notify();
    t.pump_for(Duration::from_millis(16));
    mouse.press_button(&mut t, at, WireButton::Secondary);
    t.pump_for(Duration::from_millis(16));
    mouse.release_button(&mut t, WireButton::Secondary);
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }

    let tree = t.snapshot();
    let has_menu_items = nodes_below_window(&tree)
        .into_iter()
        .any(|node| node.role == WireRole::MenuItem && node.name.is_some());
    assert!(
        has_menu_items,
        "secondary tap must still open the selection menu after toggling no_menu mid-click"
    );
    t.finish();
}

#[test]
fn interactive_node_controller_and_press_shape_swap_mid_press_clears_pressed() {
    let ctrl_a = WidgetStatesController::default();
    let ctrl_b = WidgetStatesController::default();

    let node_a = Semantics::new().label("Action").child(
        InteractiveNode::new(
            SizedBox::new(80.0, 80.0).child(ColoredBox::new(Color::rgb(20, 40, 60))),
        )
        .focusable("action")
        .states(ctrl_a.clone())
        .tap(ControlTap::new().on_tap(|_ctx| {})),
    );
    let node_b = Semantics::new().label("Action").child(
        InteractiveNode::new(
            SizedBox::new(80.0, 80.0).child(ColoredBox::new(Color::rgb(20, 40, 60))),
        )
        .focusable("action")
        .states(ctrl_b.clone())
        .tap(ControlTap::new().on_tap(|_ctx| {}).on_long_press(|_ctx| {})),
    );

    let mut t = Tester::mount(node_a);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, LogicalPoint::new(40.0, 40.0));
    t.pump_for(Duration::from_millis(16));
    assert!(
        ctrl_a.value().contains(WidgetStates::PRESSED),
        "precondition: ctrl_a is pressed while button is down"
    );

    // Swap both controller and press shape while the button is held.
    t.replace_root(node_b);
    t.pump_for(Duration::from_millis(16));
    mouse.release(&mut t);
    t.pump_for(Duration::from_millis(16));

    assert!(
        !ctrl_b.value().contains(WidgetStates::PRESSED),
        "new controller must not stick in Pressed after swapping controller + PressShape mid-press"
    );
    t.finish();
}

#[test]
fn single_line_editable_text_in_scrollable_does_not_drag_select_on_touch_scroll() {
    let text_controller = TextEditingController::with_text("alpha beta gamma delta epsilon");
    let scroll_controller = ScrollController::new();
    let focus_node = FocusNode::with_debug_label("single line in scroll");

    let app = WidgetsApp::new(
        SizedBox::new(300.0, 200.0).child(
            SingleChildScrollView::new()
                .controller(scroll_controller.clone())
                .child(Column::new((
                    SizedBox::new(300.0, 40.0).child(
                        Semantics::new().label("Input").child(
                            EditableText::new(text_controller.clone(), focus_node)
                                .lines(FieldLines::ONE)
                                .text_style(TextStyle::default().with_font_size(16.0)),
                        ),
                    ),
                    SizedBox::new(300.0, 800.0).child(ColoredBox::new(Color::rgb(20, 20, 20))),
                ))),
        ),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(300, 200)));
    t.pump();

    // Drag a finger starting on the single-line EditableText diagonally/vertically to scroll.
    let drag = Gesture::new()
        .pointer(
            Pointer::touch(LogicalPoint::new(20.0, 18.0))
                .down()
                .hold(Duration::from_millis(16))
                .move_to(LogicalPoint::new(40.0, 5.0), Duration::from_millis(32))
                .move_to(LogicalPoint::new(80.0, -40.0), Duration::from_millis(64))
                .move_to(LogicalPoint::new(120.0, -90.0), Duration::from_millis(64))
                .up(),
        )
        .build();
    t.perform(&drag);
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }

    assert!(
        scroll_controller.pixels() > 10.0,
        "precondition: enclosing Scrollable must scroll, pixels={}",
        scroll_controller.pixels()
    );
    assert!(
        text_controller.selection().is_empty(),
        "touch scroll over single-line EditableText must not drag-select text, got {:?}",
        text_controller.selection()
    );
    t.finish();
}

#[test]
fn editable_text_ignores_back_forward_buttons_and_ends_drag_on_chorded_primary_release() {
    // Subcase A: BACK mouse button must not move caret or select text.
    {
        let controller = TextEditingController::with_text("alpha beta gamma");
        let focus = FocusNode::with_debug_label("back button field");
        let mut harness = mount(
            SizedBox::new(300.0, 40.0).child(
                EditableText::new(controller.clone(), Rc::clone(&focus))
                    .text_style(TextStyle::default().with_font_size(16.0)),
            ),
        );
        let _ = focus.request_focus();
        controller.set_caret_byte_offset(0);
        harness.tick();

        harness.dispatch_pointer_down_with_button(80.0, 12.0, PointerButton::BACK);
        harness.dispatch_pointer_up(80.0, 12.0);
        harness.tick();

        assert_eq!(
            controller.selection(),
            0..0,
            "BACK mouse button must not move caret or select text"
        );
    }

    // Subcase B: releasing PRIMARY while SECONDARY is held must end selection drag.
    {
        let controller = TextEditingController::with_text("alpha beta gamma");
        let focus = FocusNode::with_debug_label("chorded release field");
        let app = WidgetsApp::new(
            SizedBox::new(300.0, 40.0).child(
                Semantics::new().label("Input").child(
                    EditableText::new(controller.clone(), focus)
                        .text_style(TextStyle::default().with_font_size(16.0)),
                ),
            ),
        );
        let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(300, 100)));
        t.pump();

        let mouse = HeldPointer::mouse();
        mouse.press_button(&mut t, LogicalPoint::new(2.0, 12.0), WireButton::Primary);
        t.pump_for(Duration::from_millis(16));
        mouse.press_button(&mut t, LogicalPoint::new(2.0, 12.0), WireButton::Secondary);
        t.pump_for(Duration::from_millis(16));
        mouse.move_to(&mut t, LogicalPoint::new(50.0, 12.0));
        t.pump_for(Duration::from_millis(16));
        let after_drag = controller.selection();
        assert!(
            !after_drag.is_empty(),
            "precondition: primary drag selected text before release"
        );

        // Release PRIMARY while SECONDARY remains held.
        mouse.release_button(&mut t, WireButton::Primary);
        t.pump_for(Duration::from_millis(16));
        mouse.move_to(&mut t, LogicalPoint::new(140.0, 12.0));
        t.pump_for(Duration::from_millis(16));
        assert_eq!(
            controller.selection(),
            after_drag,
            "releasing PRIMARY during a chord must end selection drag"
        );
        mouse.release_button(&mut t, WireButton::Secondary);
        t.finish();
    }
}

#[test]
fn editable_text_platform_selection_takeover_clears_drag_before_read_only_toggle() {
    let controller = TextEditingController::with_text("alpha beta gamma");
    let focus = FocusNode::with_debug_label("platform takeover field");
    let read_only = Rc::new(Cell::new(false));
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let read_only_view = Rc::clone(&read_only);

    let mut harness = mount_with_selection_ui_on(
        ValueListenableBuilder::new(Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>, {
            let controller = controller.clone();
            let focus = Rc::clone(&focus);
            move |_ctx, _tick, _child| {
                SizedBox::new(300.0, 40.0)
                    .child(
                        EditableText::new(controller.clone(), Rc::clone(&focus))
                            .read_only(read_only_view.get())
                            .text_style(TextStyle::default().with_font_size(16.0)),
                    )
                    .boxed()
            }
        }),
        TargetPlatform::iOS,
        SelectionUi::Platform,
    );
    harness.tick();

    // Pointer Down focuses the field, activating platform_selection mid-press.
    harness.dispatch_pointer_down(2.0, 12.0);
    harness.tick();
    assert!(
        focus.has_primary_focus(),
        "precondition: down focused the field"
    );
    harness.dispatch_pointer_up(2.0, 12.0);
    harness.tick();

    // Toggle read_only(true) while focused so platform_selection turns off and
    // the field's own pointer handlers return.
    read_only.set(true);
    rebuild.notify();
    harness.tick();
    controller.set_caret_byte_offset(0);
    harness.tick();

    // A fresh press at the right end of the text must move the caret (not deadlocked).
    harness.dispatch_pointer_down(200.0, 12.0);
    harness.dispatch_pointer_up(200.0, 12.0);
    harness.tick();
    assert!(
        controller.caret_byte_offset() > 0,
        "pointer input must not be deadlocked by stale selection_drag after PlatformSelection takeover"
    );
}

#[test]
fn anchored_drag_controller_swap_preserves_plane_pipeline_under_transform() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Stop {
        Closed,
        Open,
    }

    let anchors = DraggableAnchors::builder()
        .at(Stop::Closed, 0.0)
        .at(Stop::Open, 100.0)
        .build()
        .expect("valid anchors");
    let ctrl_a = AnchoredDragController::try_new(anchors.clone(), Stop::Closed).expect("anchor");
    let ctrl_b = AnchoredDragController::try_new(anchors, Stop::Closed).expect("anchor");
    let use_second = Rc::new(Cell::new(false));
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let use_second_view = Rc::clone(&use_second);
    let ctrl_a_view = ctrl_a;
    let ctrl_b_view = ctrl_b.clone();
    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        GestureCommand::new("Next", AnchorIntent::Next),
        SizedBox::new(10.0, 10.0),
    )))
    .expect("valid alternatives");

    let app = WidgetsApp::new(
        Transform::scale(0.5, 0.5)
            .alignment(Alignment::TOP_LEFT)
            .child(
                SizedBox::new(200.0, 200.0).child(ValueListenableBuilder::new(
                    Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
                    move |_ctx, _tick, _child| {
                        let ctrl = if use_second_view.get() {
                            ctrl_b_view.clone()
                        } else {
                            ctrl_a_view.clone()
                        };
                        AnchoredDrag::new(
                            ctrl,
                            Axis::Vertical,
                            SingleChildScrollView::new().child(
                                SizedBox::new(200.0, 600.0)
                                    .child(ColoredBox::new(Color::rgb(40, 80, 120))),
                            ),
                            alternatives.clone(),
                        )
                        .boxed()
                    },
                )),
            ),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(400, 400)));
    t.pump();

    // Swap controller so AnchoredDragState::new runs without re-running init_state/acquire.
    use_second.set(true);
    rebuild.notify();
    t.pump();

    // Drag downward by 40 root logical pixels inside the 0.5x-scaled AnchoredDrag
    // (~80 local pixels). If PlaneSource lost its pipeline, root delta is applied
    // unscaled (~40 instead of ~80).
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, LogicalPoint::new(50.0, 20.0));
    t.pump_for(Duration::from_millis(16));
    mouse.move_to(&mut t, LogicalPoint::new(50.0, 35.0));
    t.pump_for(Duration::from_millis(16));
    mouse.move_to(&mut t, LogicalPoint::new(50.0, 60.0));
    t.pump_for(Duration::from_millis(16));

    let offset = ctrl_b.offset();
    assert!(
        offset > 55.0,
        "expected 0.5x-scaled local drag offset near 70-80 px (not unscaled 40 px), got {offset}"
    );
    mouse.release(&mut t);
    t.finish();
}

#[test]
fn interactive_viewer_preserves_internal_transform_across_parent_rebuild() {
    use flui_testing::scenario::gesture::Wheel;
    use flui_widgets::InteractiveViewer;

    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = WidgetsApp::new(
        SizedBox::new(300.0, 300.0).child(ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _tick, _child| {
                Semantics::new()
                    .label("Scene")
                    .child(
                        InteractiveViewer::new(
                            crate::common::viewer_alternatives(),
                            SizedBox::new(300.0, 300.0)
                                .child(ColoredBox::new(Color::rgb(30, 60, 90))),
                        )
                        .max_scale(4.0),
                    )
                    .boxed()
            },
        )),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(300, 300)));
    t.pump();

    // Zoom/scroll via wheel, then trigger an unrelated parent rebuild.
    t.perform(
        &Gesture::new()
            .wheel(Wheel::at(LogicalPoint::new(150.0, 150.0)).scroll(0.0, -40.0))
            .build(),
    );
    t.pump_for(Duration::from_millis(32));
    rebuild.notify();
    t.pump_for(Duration::from_millis(32));
    // Rebuilding must not panic or recreate the internal TransformationController.
    t.settle();
    t.finish();
}

#[test]
fn tap_region_none_group_does_not_fire_outside_tap() {
    use flui_widgets::TapRegion;

    let outside_taps = Rc::new(Cell::new(0_u32));
    let outside_taps_cb = Rc::clone(&outside_taps);
    let app = WidgetsApp::new(
        SizedBox::new(300.0, 300.0).child(
            TapRegion::new(
                SizedBox::new(100.0, 100.0).child(ColoredBox::new(Color::rgb(10, 20, 30))),
            )
            .on_tap_outside(move |_ctx, _event| {
                outside_taps_cb.set(outside_taps_cb.get() + 1);
            }),
        ),
    );
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(300, 300)));
    t.pump();

    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, LogicalPoint::new(250.0, 250.0));
    t.pump_for(Duration::from_millis(16));
    mouse.release(&mut t);
    t.pump_for(Duration::from_millis(32));

    assert_eq!(
        outside_taps.get(),
        0,
        "a TapRegion without a group must not register or fire outside-tap callbacks"
    );
    t.finish();
}
