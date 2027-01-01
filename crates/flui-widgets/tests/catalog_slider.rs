//! Mounted Slider contracts: input proposals, allocated paint and live numeric actions.
use crate::common::in_window;
use crate::keyboard_focus::{chord, down};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_interaction::events::{Key, Modifiers, NamedKey};
use flui_painting::{DrawOp, paint::PaintStyle};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::BoxConstraints;
use flui_semantics::{NumericRange, SemanticsActionInvocation};
use flui_testing::a11y::{Action, ActionData, ActionRequest, NodeId, TreeId};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{HeldPointer, Tester};
use flui_view::IntoView;
use flui_widgets::{Directionality, Semantics, SizedBox, Slider};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Proposals = Rc<RefCell<Vec<f64>>>;
fn range(value: f64, min: f64, max: f64, step: f64) -> NumericRange {
    NumericRange::try_new(value, min, max, step).expect("valid range")
}
/// The slider under its name: `Semantics::label` is how a control is named (ADR-0407 §2).
fn slider(range: NumericRange, log: &Proposals) -> Semantics {
    named(unnamed(range, log))
}
fn named(slider: Slider) -> Semantics {
    Semantics::new().label("Volume").child(slider)
}
fn unnamed(range: NumericRange, log: &Proposals) -> Slider {
    let log = Rc::clone(log);
    Slider::new(range).on_changed(move |_ctx, value| log.borrow_mut().push(value))
}
fn standard(log: &Proposals) -> Semantics {
    slider(range(25.0, 0.0, 100.0, 10.0), log)
}
/// `view` under `space`, which may be fractional, narrower than a window or unbounded.
fn mount(space: Constrain, view: impl IntoView) -> Tester {
    Tester::mount(space.child(view))
}
fn ops(t: &mut Tester) -> Vec<DrawOp> {
    let frame = t.frame();
    let painted = frame.draw_list();
    let commands = painted.commands().iter();
    commands.map(|command| command.op.clone()).collect()
}
/// The size of the slider's box, which is the clip it paints in.
fn slider_size(t: &mut Tester) -> Size {
    ops(t)
        .iter()
        .find_map(|op| match op {
            DrawOp::ClipRect { rect, .. } => Some(rect.size()),
            _ => None,
        })
        .expect("the slider clips its paint")
}
fn thumb(t: &mut Tester) -> f64 {
    ops(t)
        .iter()
        .find_map(|op| match op {
            DrawOp::Circle { center, paint, .. } if paint.style == PaintStyle::Fill => {
                Some(center.x)
            }
            _ => None,
        })
        .expect("thumb was painted")
}
fn rings(t: &mut Tester) -> usize {
    ops(t)
        .iter()
        .filter(
            |op| matches!(op, DrawOp::Circle { paint, .. } if paint.style == PaintStyle::Stroke),
        )
        .count()
}
fn point(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}
fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(point(x, y)));
}
fn semantic_node(t: &mut Tester) -> NodeId {
    let tree = t.platform().accessibility_tree();
    tree.find_by_label("Volume")
        .expect("numeric slider node")
        .id()
}
/// The slider's action for `action`, held to run after the application changed.
fn held(t: &mut Tester, action: Action, data: Option<ActionData>) -> SemanticsActionInvocation {
    let node = semantic_node(t);
    t.platform()
        .resolve_accessibility_action(&request(action, node, data))
        .expect("the slider offers it")
}
fn request(action: Action, node: NodeId, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: node,
        data,
    }
}
fn semantic_mount(log: &Proposals) -> Tester {
    let mut t = in_window(standard(log), 100, 32);
    t.pump();
    t
}
fn key(t: &mut Tester, named: NamedKey) -> bool {
    down(t, &Key::Named(named))
}

#[test]
pub(crate) fn slider_uses_allocated_fractional_bounds_for_paint_and_pointer_mapping() {
    fn check(space: Constrain) {
        let log = Proposals::default();
        let mut t = mount(space, standard(&log));
        assert_eq!(slider_size(&mut t), Size::new(80.5, 18.25));
        assert_eq!(thumb(&mut t), 24.125);
        assert!(ops(&mut t).iter().any(|op| matches!(op, DrawOp::ClipRect { rect, .. } if rect.width() == 80.5 && rect.height() == 18.25)));
        tap(&mut t, 8.0, 9.0);
        tap(&mut t, 72.5, 9.0);
        assert_eq!(&*log.borrow(), &[0.0, 100.0]);
        tap(&mut t, 90.0, 9.0);
        assert_eq!(
            log.borrow().len(),
            2,
            "outside allocated bounds cannot hit control"
        );
        t.finish();
    }
    fn tight_case() {
        check(Constrain::tight(Size::new(80.5, 18.25)));
    }
    fn loose_case() {
        check(Constrain::loose(Size::new(80.5, 18.25)));
    }
    fn unbounded_case() {
        let log = Proposals::default();
        let mut t = mount(
            Constrain::new(BoxConstraints::UNCONSTRAINED),
            standard(&log),
        );
        assert_eq!(slider_size(&mut t), Size::new(160.0, 32.0));
        t.finish();
    }
    crate::common::cases::run_cases(
        "slider allocated geometry",
        &[
            ("tight_fractional", tight_case),
            ("loose_fractional", loose_case),
            ("unbounded_preference", unbounded_case),
        ],
    );
}

#[test]
pub(crate) fn slider_drag_proposals_do_not_commit_without_parent_update() {
    let log = Proposals::default();
    let mut t = semantic_mount(&log);
    let before = thumb(&mut t);
    let contact = HeldPointer::mouse();
    contact.press(&mut t, point(29.0, 16.0));
    contact.move_to(&mut t, point(71.0, 16.0));
    contact.move_to(&mut t, point(50.0, 16.0));
    contact.release(&mut t);
    assert!(
        log.borrow().contains(&75.0),
        "real arena accepted horizontal drag"
    );
    assert_eq!(log.borrow().last(), Some(&50.0));
    assert!(key(&mut t, NamedKey::ArrowRight));
    assert_eq!(
        log.borrow().last(),
        Some(&35.0),
        "step after a drag proposal reads the owner's unchanged value"
    );
    t.pump();
    assert_eq!(
        thumb(&mut t),
        before,
        "proposals alone do not commit the thumb"
    );
    assert_eq!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Volume")
            .expect("slider")
            .raw()
            .numeric_value(),
        Some(25.0)
    );
    t.replace_root(slider(range(50.0, 0.0, 100.0, 10.0), &log));
    assert_eq!(thumb(&mut t), 50.0);
    assert_eq!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Volume")
            .expect("slider")
            .raw()
            .numeric_value(),
        Some(50.0)
    );
    t.finish();
}

#[test]
pub(crate) fn slider_ambient_rtl_and_explicit_override_mirror_input_and_thumb() {
    let log = Proposals::default();
    let mut t = in_window(
        Directionality::new(TextDirection::Rtl, standard(&log)),
        100,
        32,
    );
    assert_eq!(thumb(&mut t), 71.0);
    tap(&mut t, 8.0, 16.0);
    assert_eq!(log.borrow().last(), Some(&100.0));
    assert!(key(&mut t, NamedKey::ArrowRight));
    assert_eq!(log.borrow().last(), Some(&15.0));
    t.replace_root(Directionality::new(
        TextDirection::Rtl,
        named(unnamed(range(25.0, 0.0, 100.0, 10.0), &log).text_direction(TextDirection::Ltr)),
    ));
    assert_eq!(thumb(&mut t), 29.0);
    tap(&mut t, 8.0, 16.0);
    assert_eq!(log.borrow().last(), Some(&0.0));
    assert!(key(&mut t, NamedKey::ArrowRight));
    assert_eq!(log.borrow().last(), Some(&35.0));
    t.replace_root(Directionality::new(TextDirection::Ltr, standard(&log)));
    assert_eq!(
        thumb(&mut t),
        29.0,
        "ambient dependency updates actual painter"
    );
    t.finish();
}

#[test]
pub(crate) fn slider_extreme_range_interpolation_and_step_remain_finite() {
    let log = Proposals::default();
    let mut t = in_window(
        slider(range(0.0, -f64::MAX, f64::MAX, f64::MAX), &log),
        100,
        32,
    );
    assert_eq!(thumb(&mut t), 50.0);
    tap(&mut t, 29.0, 16.0);
    tap(&mut t, 50.0, 16.0);
    tap(&mut t, 71.0, 16.0);
    assert_eq!(&*log.borrow(), &[-f64::MAX / 2.0, 0.0, f64::MAX / 2.0]);
    t.replace_root(slider(
        range(f64::MAX / 2.0, -f64::MAX, f64::MAX, f64::MAX),
        &log,
    ));
    assert!(key(&mut t, NamedKey::ArrowRight));
    assert_eq!(
        log.borrow().last(),
        Some(&f64::MAX),
        "overflowing positive step saturates"
    );
    t.replace_root(slider(
        range(-f64::MAX / 2.0, -f64::MAX, f64::MAX, f64::MAX),
        &log,
    ));
    assert!(key(&mut t, NamedKey::ArrowLeft));
    assert_eq!(log.borrow().last(), Some(&-f64::MAX));
    assert!(log.borrow().iter().all(|value| value.is_finite()));
    t.finish();
}

#[test]
pub(crate) fn slider_degenerate_geometry_or_span_is_inert() {
    let log = Proposals::default();
    let mut t = mount(Constrain::tight(Size::new(0.0, 32.0)), standard(&log));
    tap(&mut t, 0.0, 16.0);
    assert!(
        log.borrow().is_empty(),
        "zero-width pointer mapping is inert"
    );
    // Geometry gates pointers, not otherwise valid numeric input: platform
    // input after a resize to zero width is still admitted.
    let narrow = |width: f64| {
        let slider = SizedBox::new(width, 32.0).child(standard(&log));
        Constrain::loose(Size::new(100.0, 32.0)).child(slider)
    };
    let mut numeric = Tester::mount(narrow(100.0));
    numeric.pump();
    let node = semantic_node(&mut numeric);
    numeric
        .platform()
        .accessibility_action(request(Action::Focus, node, None))
        .expect("focus before resize");
    numeric.replace_root(narrow(0.0));
    let node = semantic_node(&mut numeric);
    let listener = numeric.platform().accessibility_listener();
    listener(request(
        Action::SetValue,
        node,
        Some(ActionData::NumericValue(33.125)),
    ));
    numeric.pump();
    assert!(key(&mut numeric, NamedKey::ArrowRight));
    assert_eq!(
        &*log.borrow(),
        &[33.125, 35.0],
        "zero geometry does not add a numeric admission rule"
    );
    log.borrow_mut().clear();
    t.expect_finding(AuditRule::Unreachable, "the slider has no width");
    t.finish();
    let mut t = in_window(slider(range(7.0, 7.0, 7.0, 1.0), &log), 100, 32);
    t.pump();
    tap(&mut t, 50.0, 16.0);
    assert!(log.borrow().is_empty());
    assert!(!key(&mut t, NamedKey::ArrowRight));
    assert!(
        !t.platform()
            .accessibility_tree()
            .find_by_label("Volume")
            .expect("slider")
            .supports_action(Action::Increment)
    );
    t.finish();
    numeric.expect_finding(AuditRule::Unreachable, "the slider is resized to no width");
    numeric.finish();
}

#[test]
pub(crate) fn slider_focus_keys_and_semantic_actions_share_controlled_proposals() {
    let log = Proposals::default();
    let mut t = semantic_mount(&log);
    let node = semantic_node(&mut t);
    assert_eq!(rings(&mut t), 0);
    t.platform()
        .accessibility_action(request(Action::Focus, node, None))
        .expect("real focus route");
    t.pump();
    assert_eq!(rings(&mut t), 1, "focus edge repaints outline");
    for named in [
        NamedKey::ArrowRight,
        NamedKey::ArrowLeft,
        NamedKey::Home,
        NamedKey::End,
    ] {
        assert!(key(&mut t, named));
    }
    assert_eq!(&*log.borrow(), &[35.0, 15.0, 0.0, 100.0]);
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
        assert!(chord(&mut t, &Key::character("+"), modifiers));
        assert_eq!(log.borrow().last(), Some(&35.0));
    }
    let shifted_arrow = Key::Named(NamedKey::ArrowRight);
    assert!(!chord(&mut t, &shifted_arrow, Modifiers::SHIFT));
    log.borrow_mut().truncate(4);
    let listener = t.platform().accessibility_listener();
    listener(request(Action::Increment, node, None));
    t.pump();
    listener(request(Action::Decrement, node, None));
    t.pump();
    listener(request(
        Action::SetValue,
        node,
        Some(ActionData::NumericValue(33.125)),
    ));
    t.pump();
    assert_eq!(
        &log.borrow()[4..],
        &[35.0, 15.0, 33.125],
        "setter is exact rather than step-snapped"
    );
    let count = log.borrow().len();
    for data in [
        None,
        Some(ActionData::NumericValue(f64::NAN)),
        Some(ActionData::NumericValue(f64::INFINITY)),
        Some(ActionData::NumericValue(101.0)),
        Some(ActionData::Value("not numeric".into())),
    ] {
        listener(request(Action::SetValue, node, data));
        t.pump();
    }
    assert_eq!(
        log.borrow().len(),
        count,
        "malformed and excluded values do not invoke callbacks"
    );

    t.replace_root(standard(&log));
    // The focused node persists but the actual canvas shrinks with its parent.
    // A separate mount exercises the outline where its radius exceeds bounds.
    let mut tiny = mount(Constrain::tight(Size::new(3.5, 2.25)), standard(&log));
    tiny.pump();
    let node = semantic_node(&mut tiny);
    tiny.platform()
        .accessibility_action(request(Action::Focus, node, None))
        .expect("focus tiny control");
    tiny.pump();
    assert_eq!(rings(&mut tiny), 1);
    let commands = ops(&mut tiny);
    let clip = commands.iter().position(|op| matches!(op, DrawOp::ClipRect { rect, .. } if rect.width() == 3.5 && rect.height() == 2.25)).expect("actual tiny allocation clip");
    let outline = commands
        .iter()
        .position(
            |op| matches!(op, DrawOp::Circle { paint, .. } if paint.style == PaintStyle::Stroke),
        )
        .expect("outline paint");
    assert!(clip < outline, "outline is emitted inside allocated clip");
    t.finish();
    tiny.finish();
}

#[test]
pub(crate) fn slider_disable_callback_replacement_and_unmount_retire_old_actions() {
    let log = Proposals::default();
    let replacement = Proposals::default();
    let mut t = semantic_mount(&log);
    let to_eighty = Some(ActionData::NumericValue(80.0));
    let invocation = held(&mut t, Action::SetValue, to_eighty);
    t.replace_root(slider(range(25.0, 0.0, 50.0, 5.0), &replacement));
    let _ = t.platform().run_accessibility_action(invocation);
    assert!(
        replacement.borrow().is_empty(),
        "cached setter rechecks current narrowed range"
    );
    assert!(log.borrow().is_empty());
    // An accepted down survives an ordinary controlled configuration update.
    // Up invokes the current callback, not the one registered at contact time.
    let contact = HeldPointer::mouse();
    contact.press(&mut t, point(71.0, 16.0));
    t.replace_root(slider(range(25.0, 0.0, 50.0, 5.0), &log));
    contact.release(&mut t);
    assert_eq!(&*log.borrow(), &[37.5]);
    assert!(replacement.borrow().is_empty());
    log.borrow_mut().clear();
    t.replace_root(slider(range(25.0, 0.0, 50.0, 5.0), &replacement));
    let node = semantic_node(&mut t);
    t.platform()
        .accessibility_action(request(
            Action::SetValue,
            node,
            Some(ActionData::NumericValue(33.125)),
        ))
        .expect("current setter");
    assert_eq!(&*replacement.borrow(), &[33.125]);
    let old = held(&mut t, Action::Increment, None);
    let contact = HeldPointer::mouse();
    contact.press(&mut t, point(71.0, 16.0));
    t.replace_root(named(Slider::new(range(25.0, 0.0, 50.0, 5.0))));
    contact.release(&mut t);
    tap(&mut t, 50.0, 16.0);
    assert!(!key(&mut t, NamedKey::ArrowRight));
    let _ = t.platform().run_accessibility_action(old);
    assert_eq!(
        replacement.borrow().len(),
        1,
        "disablement retires current callbacks"
    );
    // Cache a fresh action, remove its owner, then exercise a replacement owner
    // in the same presentation to prove the stale request cannot break progress.
    t.replace_root(standard(&replacement));
    tap(&mut t, 50.0, 16.0);
    assert_eq!(
        &*replacement.borrow(),
        &[33.125, 50.0],
        "next contact succeeds after mid-contact disablement"
    );
    // An arena-accepted drag is also cancelled by disabling the consumer.
    // Reenabling must admit a new contact after the interrupted terminal event.
    {
        let mouse = HeldPointer::mouse();
        let drag_log = Proposals::default();
        let mut drag = in_window(standard(&drag_log), 100, 32);
        mouse.press(&mut drag, point(29.0, 16.0));
        mouse.move_to(&mut drag, point(71.0, 16.0));
        assert!(drag_log.borrow().contains(&75.0));
        let accepted = drag_log.borrow().len();
        drag.replace_root(Slider::new(range(25.0, 0.0, 100.0, 10.0)));
        mouse.move_to(&mut drag, point(50.0, 16.0));
        mouse.release(&mut drag);
        assert_eq!(drag_log.borrow().len(), accepted);
        drag.replace_root(standard(&drag_log));
        tap(&mut drag, 50.0, 16.0);
        assert_eq!(drag_log.borrow().len(), accepted + 1);
        assert_eq!(drag_log.borrow().last(), Some(&50.0));
        drag.finish();
    }
    let stale = held(&mut t, Action::Increment, None);
    t.replace_root(SizedBox::new(100.0, 32.0));
    let _ = t.platform().run_accessibility_action(stale);
    assert_eq!(replacement.borrow().len(), 2);
    t.replace_root(standard(&replacement));
    let node = semantic_node(&mut t);
    t.platform()
        .accessibility_action(request(Action::Increment, node, None))
        .expect("replacement owner remains usable");
    assert_eq!(&*replacement.borrow(), &[33.125, 50.0, 35.0]);
    t.finish();
}

#[test]
pub(crate) fn slider_focus_manager_close_during_pointer_focus_rejects_proposal() {
    let log = Proposals::default();
    let mut t = in_window(standard(&log), 100, 32);
    let manager = t.platform().focus_manager();
    let closing = Rc::downgrade(&manager);
    let closed = Rc::new(Cell::new(false));
    let observed = Rc::clone(&closed);
    let _listening = manager.listen(move |_previous, current| {
        if current.is_some() {
            observed.set(true);
            closing.upgrade().expect("live focus manager").close();
        }
    });
    tap(&mut t, 71.0, 16.0);
    assert!(closed.get(), "actual focus listener closed its manager");
    assert!(manager.is_closed());
    assert!(manager.primary_focus().is_none());
    assert!(
        log.borrow().is_empty(),
        "detached focus cannot propose after reentry"
    );
    // This closes only the focus manager; the next independent presentation
    // must still accept input through its own live manager and writer context.
    let healthy_log = Proposals::default();
    let mut healthy = in_window(standard(&healthy_log), 100, 32);
    tap(&mut healthy, 71.0, 16.0);
    assert_eq!(&*healthy_log.borrow(), &[75.0]);
    t.expect_finding(AuditRule::NoKeyboard, "its focus manager is closed");
    t.finish();
    healthy.finish();
}
