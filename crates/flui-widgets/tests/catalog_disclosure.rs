//! Public disclosure flows: controlled changes, real focus, and composited output.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_interaction::events::{Code, Key, KeyPress, KeyState, NamedKey};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_painting::DrawOp;

use flui_objects::{RenderClipRect, RenderCustomPaint, RenderFlex};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_testing::a11y::{Action, ActionRequest, NodeId, TreeId};
use flui_testing::fixture::Constrain;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::{AuditRule, HeldPointer, Tester};
use flui_view::{BuildContext, IntoView, StatelessView, View};
use flui_widgets::{
    ColoredBox, Directionality, Disclosure, ExpansionState, GestureDetector, OverflowBox,
    Semantics, SizedBox,
};

use crate::common::loosely;

type Proposals = Rc<RefCell<Vec<ExpansionState>>>;

/// Why the body of [`section`] is pressed by a pointer alone.
const BODY_TAP: &str = "the body counts the taps that reach it";

fn section(
    state: ExpansionState,
    proposals: Option<&Proposals>,
    body_taps: &Rc<Cell<usize>>,
) -> Disclosure {
    let taps = Rc::clone(body_taps);
    let header = Semantics::new()
        .label("Section")
        .child(SizedBox::new(60.0, 24.0));
    let body = Semantics::new().container(true).label("Body").child(
        GestureDetector::new()
            .on_tap(move |_| taps.set(taps.get() + 1))
            .child(SizedBox::new(60.0, 30.0).child(ColoredBox::new(Color::RED))),
    );
    let view = Disclosure::new(state, header, body);
    match proposals {
        Some(proposals) => {
            let proposals = Rc::clone(proposals);
            view.on_changed(move |_ctx, state| proposals.borrow_mut().push(state))
        }
        None => view,
    }
}

/// `view` at the size it asks for, up to 200 by 200, and the same in place of what is shown.
fn shown(view: impl IntoView) -> Tester {
    loosely(view, 200.0)
}

fn show(t: &mut Tester, view: impl IntoView) {
    t.replace_root(Constrain::loose(Size::new(200.0, 200.0)).child(view));
}

fn tap(t: &mut Tester, x: f64, y: f64) {
    let finger = HeldPointer::touch();
    finger.press(t, LogicalPoint::new(x, y));
    finger.release(t);
}

fn header_node(t: &mut Tester) -> NodeId {
    t.pump();
    t.platform()
        .accessibility_tree()
        .find_by_label("Section")
        .expect("one accessible header")
        .id()
}

fn request(id: NodeId, action: Action) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: id,
        data: None,
    }
}

fn action(t: &mut Tester, id: NodeId, action: Action) {
    t.platform()
        .accessibility_action(request(id, action))
        .expect("the header advertises the requested action");
}

/// Press and release `key`; whether either half was consumed (Space activates
/// on its release).
fn key(t: &mut Tester, key: Key) -> bool {
    [KeyState::Down(KeyPress::First), KeyState::Up]
        .into_iter()
        .map(|state| {
            let event = KeyEventBuilder::new(Code::Unidentified)
                .key(key.clone())
                .state(state);
            t.platform().key(event.build())
        })
        .fold(false, |consumed, half| consumed | half)
}

fn indicator_lines(t: &mut Tester) -> Vec<(Point, Point, f64, Color)> {
    t.frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Line { p1, p2, paint } => Some((*p1, *p2, paint.stroke_width, paint.color)),
            _ => None,
        })
        .collect()
}

fn has_body_command(t: &mut Tester) -> bool {
    !body_paint(t).is_empty()
}

/// Where the body is drawn in the window, and what its clips leave there.
struct BodyPaint {
    recorded: Rect,
    clip: Option<Rect>,
}

impl BodyPaint {
    fn visible(&self) -> Option<Rect> {
        let left = match self.clip {
            Some(clip) => self.recorded.intersect(&clip),
            None => Some(self.recorded),
        };
        left.filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)
    }
}

fn body_paint(t: &mut Tester) -> Vec<BodyPaint> {
    t.frame()
        .shown_commands()
        .iter()
        .filter_map(|shown| match &shown.command.op {
            DrawOp::Rect { rect, paint } if paint.color == Color::RED => Some(BodyPaint {
                recorded: shown.command.transform.transform_rect(rect),
                clip: shown.clip,
            }),
            _ => None,
        })
        .collect()
}

/// Where the frame has a render object.
fn placed(geometry: &RenderGeometry) -> Rect {
    geometry.rect().expect("it is laid out")
}

fn paints_body(t: &mut Tester) -> bool {
    body_paint(t).iter().any(|paint| paint.visible().is_some())
}

#[test]
pub(crate) fn disclosure_proposes_controlled_changes_and_retains_real_header_focus() {
    let proposals = Rc::new(RefCell::new(Vec::new()));
    let taps = Rc::new(Cell::new(0));
    let mut t = shown(section(ExpansionState::Collapsed, Some(&proposals), &taps));
    let id = header_node(&mut t);
    let tree = t.platform().accessibility_tree();
    let header = tree.find_by_label("Section").expect("one coherent header");
    assert!(header.supports_action(Action::Focus));
    assert!(header.supports_action(Action::Expand));
    assert!(!header.supports_action(Action::Collapse));
    assert_eq!(header.raw().is_expanded(), Some(false));
    let lines = indicator_lines(&mut t);
    assert_eq!(lines.len(), 2, "the collapsed affordance actually paints");
    assert!(lines.iter().all(|line| line.3 == Color::BLACK));
    assert!(
        lines[0].1.x > lines[0].0.x,
        "LTR collapsed chevron points forward"
    );
    assert!(!has_body_command(&mut t));
    assert!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Body")
            .is_err()
    );
    tap(&mut t, 20.0, 10.0);
    t.pump();
    assert_eq!(*proposals.borrow(), vec![ExpansionState::Expanded]);
    assert!(
        !has_body_command(&mut t),
        "a proposal does not mutate controlled state"
    );
    let focused = t
        .platform()
        .focus_manager()
        .primary_focus()
        .expect("header tap takes focus");
    assert!(
        indicator_lines(&mut t)[0].2 > lines[0].2,
        "focus changes the painted indicator"
    );
    assert!(key(&mut t, Key::Named(NamedKey::Enter)));
    assert!(key(&mut t, Key::character(" ")));
    assert_eq!(
        proposals.borrow().len(),
        3,
        "both actual keys reach the header action"
    );
    let retained_expand = t
        .platform()
        .resolve_accessibility_action(&request(id, Action::Expand))
        .expect("collapsed header advertises Expand");
    action(&mut t, id, Action::Expand);
    assert_eq!(proposals.borrow().len(), 4);

    show(
        &mut t,
        section(ExpansionState::Expanded, Some(&proposals), &taps),
    );
    let expanded_id = header_node(&mut t);
    let tree = t.platform().accessibility_tree();
    let expanded_header = tree.find_by_label("Section").expect("one coherent header");
    assert!(expanded_header.supports_action(Action::Focus));
    assert!(expanded_header.supports_action(Action::Collapse));
    assert!(!expanded_header.supports_action(Action::Expand));
    assert_eq!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Section")
            .expect("one coherent header")
            .raw()
            .is_expanded(),
        Some(true)
    );
    assert_eq!(
        t.platform()
            .focus_manager()
            .primary_focus()
            .expect("focus survives owner update")
            .id(),
        focused.id()
    );
    assert!(
        paints_body(&mut t),
        "accepted expansion paints the actual body"
    );
    let tree = t.platform().accessibility_tree();
    let body = tree
        .find_by_label("Body")
        .expect("expanded body is accessible");
    let rect = tree.window_bounds(&body).expect("body has actual bounds");
    tap(&mut t, rect.x0.midpoint(rect.x1), rect.y0.midpoint(rect.y1));
    assert_eq!(taps.get(), 1, "expanded body receives actual input");
    let _ = t.platform().run_accessibility_action(retained_expand);
    assert_eq!(
        proposals.borrow().len(),
        4,
        "retained Expand is idempotent after the owner accepts expansion"
    );
    action(&mut t, expanded_id, Action::Collapse);
    assert_eq!(proposals.borrow().last(), Some(&ExpansionState::Collapsed));
    let retained_collapse = t
        .platform()
        .resolve_accessibility_action(&request(expanded_id, Action::Collapse))
        .expect("expanded header advertises Collapse");
    show(
        &mut t,
        section(ExpansionState::Collapsed, Some(&proposals), &taps),
    );
    let _ = t.platform().run_accessibility_action(retained_collapse);
    assert_eq!(
        proposals.borrow().len(),
        5,
        "retained Collapse is idempotent after the owner accepts collapse"
    );
    assert!(!has_body_command(&mut t));
    tap(&mut t, rect.x0.midpoint(rect.x1), rect.y0.midpoint(rect.y1));
    assert_eq!(
        taps.get(),
        1,
        "collapsed body cannot receive input at its old location"
    );
    t.finish();
}

#[test]
pub(crate) fn disclosure_disabled_and_replaced_handlers_do_not_run_old_proposals() {
    let old = Rc::new(RefCell::new(Vec::new()));
    let next = Rc::new(RefCell::new(Vec::new()));
    let taps = Rc::new(Cell::new(0));
    let mut t = shown(section(ExpansionState::Collapsed, Some(&old), &taps));
    let id = header_node(&mut t);
    action(&mut t, id, Action::Focus);
    t.pump();
    assert!(
        t.platform().focus_manager().primary_focus().is_some(),
        "platform focus reaches actual keyboard node"
    );
    show(
        &mut t,
        section(ExpansionState::Collapsed, Some(&next), &taps),
    );
    assert!(key(&mut t, Key::Named(NamedKey::Enter)));
    assert!(old.borrow().is_empty());
    assert_eq!(*next.borrow(), vec![ExpansionState::Expanded]);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(20.0, 10.0));
    t.replace_root(section(ExpansionState::Collapsed, None, &taps));
    finger.release(&mut t);
    assert_eq!(next.borrow().len(), 1, "disabling cancels the old contact");
    let _disabled_id = header_node(&mut t);
    let tree = t.platform().accessibility_tree();
    let header = tree
        .find_by_label("Section")
        .expect("disabled header remains accessible");
    assert!(header.is_disabled());
    assert!(!header.supports_action(Action::Expand));
    assert!(!header.supports_action(Action::Collapse));
    assert!(!header.supports_action(Action::Focus));
    tap(&mut t, 20.0, 10.0);
    let _ = key(&mut t, Key::character(" "));
    assert_eq!(next.borrow().len(), 1, "disabled input proposes nothing");
    show(
        &mut t,
        section(ExpansionState::Expanded, Some(&next), &taps),
    );
    tap(&mut t, 20.0, 10.0);
    assert_eq!(
        next.borrow().len(),
        2,
        "the fresh recognizer accepts a new tap"
    );
    assert_eq!(next.borrow().last(), Some(&ExpansionState::Collapsed));
    let new_id = header_node(&mut t);
    action(&mut t, new_id, Action::Focus);
    assert!(key(&mut t, Key::character(" ")));
    assert_eq!(next.borrow().last(), Some(&ExpansionState::Collapsed));
    show(
        &mut t,
        section(ExpansionState::Expanded, Some(&next), &taps).label("Updated"),
    );
    t.pump();
    let tree = t.platform().accessibility_tree();
    let header = tree
        .find_by_label("Updated")
        .expect("explicit name reached the current header");
    assert!(
        tree.find_by_label("Section").is_err(),
        "explicit naming excludes old header descendant semantics"
    );
    assert!(
        tree.find_by_label("Body").is_ok(),
        "explicit naming does not exclude body semantics"
    );
    assert!(header.supports_action(Action::Focus));
    assert!(!header.supports_action(Action::Expand));
    assert!(header.supports_action(Action::Collapse));
    assert_eq!(header.raw().is_expanded(), Some(true));
    t.expect_finding(AuditRule::NoKeyboard, BODY_TAP);
    t.finish();
}

mod disclosure_indicator_obeys_constraints_and_explicit_reading_direction {
    use super::*;

    #[test]
    fn loose_ltr() {
        geometry(
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            TextDirection::Ltr,
            None,
        );
    }

    #[test]
    fn fractional_rtl() {
        geometry(
            BoxConstraints::tight(Size::new(100.5, 65.25)),
            TextDirection::Rtl,
            None,
        );
    }

    #[test]
    fn tight_to_eight_by_seven() {
        geometry(
            BoxConstraints::tight(Size::new(8.5, 7.25)),
            TextDirection::Ltr,
            None,
        );
    }

    #[test]
    fn tight_to_nothing() {
        geometry(
            BoxConstraints::tight(Size::new(0.0, 0.0)),
            TextDirection::Rtl,
            None,
        );
    }

    #[test]
    fn explicit_ltr() {
        geometry(
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            TextDirection::Rtl,
            Some(TextDirection::Ltr),
        );
    }
}

#[test]
pub(crate) fn disclosure_focus_reentry_cannot_activate_after_focus_manager_close() {
    let proposals = Rc::new(RefCell::new(Vec::new()));
    let taps = Rc::new(Cell::new(0));
    let mut t = shown(section(ExpansionState::Collapsed, Some(&proposals), &taps));
    let manager = t.platform().focus_manager();
    let closing = Rc::clone(&manager);
    let _listening = manager.listen(move |_old, next| {
        if next.is_some() {
            closing.close();
        }
    });
    tap(&mut t, 20.0, 10.0);
    assert!(
        manager.is_closed(),
        "focus notification really closed the focus manager"
    );
    assert!(
        proposals.borrow().is_empty(),
        "no proposal may escape after reentrant close"
    );
    t.expect_finding(
        AuditRule::NoKeyboard,
        "the focus manager was closed on purpose",
    );
    t.finish();
    let mut t = shown(section(ExpansionState::Collapsed, Some(&proposals), &taps));
    tap(&mut t, 20.0, 10.0);
    assert_eq!(
        *proposals.borrow(),
        vec![ExpansionState::Expanded],
        "an independent live control still works"
    );
    t.pump();
    t.finish();
}

#[test]
pub(crate) fn disclosure_retained_expand_after_unmount_cannot_reach_a_new_control() {
    let old = Rc::new(RefCell::new(Vec::new()));
    let next = Rc::new(RefCell::new(Vec::new()));
    let taps = Rc::new(Cell::new(0));
    let mut t = shown(section(ExpansionState::Collapsed, Some(&old), &taps));
    let id = header_node(&mut t);
    let cached = t
        .platform()
        .resolve_accessibility_action(&request(id, Action::Expand))
        .expect("mounted header advertises Expand");
    show(&mut t, SizedBox::new(20.0, 20.0));
    let _ = t.platform().run_accessibility_action(cached);
    assert!(
        old.borrow().is_empty(),
        "retained action cannot invoke unmounted owner"
    );
    show(
        &mut t,
        section(ExpansionState::Collapsed, Some(&next), &taps),
    );
    let id = header_node(&mut t);
    action(&mut t, id, Action::Expand);
    assert!(old.borrow().is_empty());
    assert_eq!(*next.borrow(), vec![ExpansionState::Expanded]);
    t.finish();
}

#[derive(Clone)]
struct RetirementCapture {
    name: &'static str,
    log: Rc<RefCell<Vec<&'static str>>>,
    fails: Rc<Cell<bool>>,
}

impl RetirementCapture {
    fn observe(&self) {
        let _ = std::hint::black_box(self);
    }
}

impl Drop for RetirementCapture {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.name);
        assert!(!self.fails.get(), "{} retirement", self.name);
    }
}

struct HostileView {
    capture: RetirementCapture,
    clone_fails: bool,
}

impl Clone for HostileView {
    fn clone(&self) -> Self {
        assert!(!self.clone_fails, "{} clone", self.capture.name);
        Self {
            capture: self.capture.clone(),
            clone_fails: false,
        }
    }
}

impl View for HostileView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for HostileView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

struct FailingConversion(&'static str);

impl IntoView for FailingConversion {
    type View = SizedBox;
    fn into_view(self) -> Self::View {
        panic!("{} conversion", self.0);
    }
}

mod disclosure_owns_constructor_clone_and_retirement_failure_tails {
    use super::*;

    #[test]
    fn constructor() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let body = HostileView {
            capture: RetirementCapture {
                name: "body",
                log: Rc::clone(&log),
                fails: Rc::new(Cell::new(false)),
            },
            clone_fails: false,
        };
        let failure = flui_foundation::panic::catch(|| {
            Disclosure::new(ExpansionState::Collapsed, FailingConversion("header"), body)
        });
        assert_panic(failure, "header conversion");
        assert_eq!(
            *log.borrow(),
            vec!["body"],
            "the constructor unwind destroys the sibling (ADR-0281)"
        );
    }

    #[test]
    fn body_conversion() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let header = HostileView {
            capture: RetirementCapture {
                name: "header",
                log: Rc::clone(&log),
                fails: Rc::new(Cell::new(false)),
            },
            clone_fails: false,
        };
        let failure = flui_foundation::panic::catch(|| {
            Disclosure::new(ExpansionState::Collapsed, header, FailingConversion("body"))
        });
        assert_panic(failure, "body conversion");
        assert_eq!(
            *log.borrow(),
            vec!["header"],
            "the converted header is destroyed by the unwind"
        );
    }

    #[test]
    fn shared_clone() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let fails = Rc::new(Cell::new(true));
        let view = Disclosure::new(
            ExpansionState::Collapsed,
            HostileView {
                capture: RetirementCapture {
                    name: "header",
                    log: Rc::clone(&log),
                    fails: Rc::clone(&fails),
                },
                clone_fails: false,
            },
            HostileView {
                capture: RetirementCapture {
                    name: "body",
                    log: Rc::clone(&log),
                    fails: Rc::clone(&fails),
                },
                clone_fails: true,
            },
        );
        // The children are shared views: cloning the section shares them, so
        // the body's own `Clone` never runs and cannot fail.
        let copy = view.clone();
        fails.set(false);
        drop(view);
        assert!(
            log.borrow().is_empty(),
            "the clone still owns the shared children"
        );
        drop(copy);
        assert_eq!(*log.borrow(), vec!["header", "body"]);
    }

    #[test]
    fn body_drop() {
        drop_case(false, true, false);
    }

    #[test]
    fn header_drop() {
        drop_case(true, false, false);
    }

    #[test]
    fn nothing_panics_on_drop() {
        drop_case(false, false, false);
    }

    #[test]
    fn callback_drop() {
        drop_case(false, false, true);
    }

    #[test]
    fn active_unwind() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let failure = flui_foundation::panic::catch(|| {
            let _view = Disclosure::new(
                ExpansionState::Collapsed,
                HostileView {
                    capture: RetirementCapture {
                        name: "header",
                        log: Rc::clone(&log),
                        fails: Rc::new(Cell::new(false)),
                    },
                    clone_fails: false,
                },
                HostileView {
                    capture: RetirementCapture {
                        name: "body",
                        log: Rc::clone(&log),
                        fails: Rc::new(Cell::new(false)),
                    },
                    clone_fails: false,
                },
            );
            panic!("outer failure");
        });
        assert_panic(failure, "outer failure");
        assert_eq!(
            *log.borrow(),
            vec!["header", "body"],
            "the incoming unwind destroys both children (ADR-0281)"
        );
    }
}

fn assert_panic<T>(failure: Result<T, flui_foundation::panic::CaughtPanic>, expected: &str) {
    let Err(payload) = failure else {
        panic!("expected {expected}");
    };
    let message = payload.text().expect("ordinary string panic");
    assert!(message.contains(expected), "first failure: {message}");
}

fn drop_case(header_fails: bool, body_fails: bool, callback_fails: bool) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let callback = RetirementCapture {
        name: "callback",
        log: Rc::clone(&log),
        fails: Rc::new(Cell::new(callback_fails)),
    };
    let view = Disclosure::new(
        ExpansionState::Collapsed,
        HostileView {
            capture: RetirementCapture {
                name: "header",
                log: Rc::clone(&log),
                fails: Rc::new(Cell::new(header_fails)),
            },
            clone_fails: false,
        },
        HostileView {
            capture: RetirementCapture {
                name: "body",
                log: Rc::clone(&log),
                fails: Rc::new(Cell::new(body_fails)),
            },
            clone_fails: false,
        },
    )
    .on_changed(move |_ctx, _state| callback.observe());
    let failure = flui_foundation::panic::catch(|| drop(view));
    assert_eq!(
        failure.is_err(),
        header_fails || body_fails || callback_fails
    );
    if let Err(payload) = failure {
        let message = payload.text().expect("ordinary string panic");
        let first = if header_fails {
            "header retirement"
        } else if body_fails {
            "body retirement"
        } else {
            "callback retirement"
        };
        assert!(
            message.contains(first),
            "first failure stays authoritative: {message}"
        );
    }
    // One failing destructor at most: the rest of the view is destroyed by
    // the unwind it starts (ADR-0281).
    assert_eq!(
        *log.borrow(),
        vec!["header", "body", "callback"],
        "every child and capture is destroyed once"
    );
    let next = Disclosure::new(
        ExpansionState::Collapsed,
        SizedBox::new(1.0, 1.0),
        SizedBox::new(1.0, 1.0),
    );
    drop(next);
}

fn geometry(constraints: BoxConstraints, ambient: TextDirection, explicit: Option<TextDirection>) {
    let taps = Rc::new(Cell::new(0));
    let proposals = Rc::new(RefCell::new(Vec::new()));
    let body_taps = Rc::clone(&taps);
    let changed = Rc::clone(&proposals);
    let mut view = Disclosure::new(
        ExpansionState::Expanded,
        SizedBox::new(60.0, 24.0),
        OverflowBox::new()
            .min_width(90.0)
            .max_width(90.0)
            .min_height(90.0)
            .max_height(90.0)
            .child(
                GestureDetector::new()
                    .on_tap(move |_| body_taps.set(body_taps.get() + 1))
                    .child(ColoredBox::new(Color::RED)),
            ),
    )
    .on_changed(move |_ctx, target| changed.borrow_mut().push(target))
    .indicator_color(Color::BLUE);
    if let Some(explicit) = explicit {
        view = view.text_direction(explicit);
    }
    let mut t =
        Tester::mount(Constrain::new(constraints).child(Directionality::new(ambient, view)));
    t.pump();
    let indicator = placed(
        &t.frame()
            .only::<Mounted<RenderCustomPaint>>()
            .expect("one indicator"),
    );
    let header = t
        .frame()
        .render_all::<Mounted<RenderFlex>>()
        .into_iter()
        .map(|row| placed(&row))
        .min_by(|a, b| a.height().total_cmp(&b.height()))
        .expect("the header is a row");
    let indicator_x = indicator.left() - header.left();
    assert!(
        indicator.width() <= constraints.max_width && indicator.height() <= constraints.max_height
    );
    let lines = indicator_lines(&mut t);
    let has_room = constraints.max_width > 0.0 && constraints.max_height > 0.0;
    if has_room {
        assert_eq!(lines.len(), 2);
        assert!(
            lines.iter().all(|line| line.3 == Color::BLUE),
            "explicit color reaches actual paint"
        );
        assert!(
            lines[0].1.y > lines[0].0.y,
            "expanded indicator points down"
        );
        if explicit.unwrap_or(ambient) == TextDirection::Rtl {
            assert!(
                indicator_x < header.width() / 2.0,
                "RTL indicator lies on the left"
            );
        } else if header.width() >= 60.0 {
            assert!(
                indicator_x > header.width() / 2.0,
                "LTR indicator lies on the right"
            );
        }
    } else {
        assert!(lines.is_empty(), "zero-sized indicator emits no paint");
    }
    let section_clip = placed(
        &t.frame()
            .only::<Mounted<RenderClipRect>>()
            .expect("the section has one clip"),
    );
    let body = body_paint(&mut t);
    assert!(
        !body.is_empty(),
        "the oversized body records actual red paint"
    );
    for paint in &body {
        assert_eq!(
            paint.clip,
            Some(section_clip),
            "the section clips the body's picture"
        );
        let expected = paint
            .recorded
            .intersect(&section_clip)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0);
        assert_eq!(
            paint.visible(),
            expected,
            "actual ancestor clip bounds determine effective body paint"
        );
    }
    if section_clip.width() < 90.0 || section_clip.height() < 90.0 {
        assert!(
            body.iter()
                .any(|paint| !section_clip.contains_rect(&paint.recorded)),
            "oversized body actually extends beyond the allocated clip"
        );
    }
    if section_clip.width() == 0.0 || section_clip.height() == 0.0 {
        assert!(!paints_body(&mut t), "zero allocation has no body paint");
    }
    let outside = Point::new(section_clip.max.x + 1.0, section_clip.max.y + 1.0);
    if section_clip.width() < 18.0 && section_clip.height() < 18.0 {
        assert!(
            body.iter().any(|paint| paint.recorded.contains(outside)),
            "outside-clip pointer lies on the actual overflowing body paint"
        );
    }
    tap(&mut t, outside.x, outside.y);
    assert_eq!(
        taps.get(),
        0,
        "clipped body cannot receive input beyond allocation"
    );
    assert!(proposals.borrow().is_empty());
    let mut collapsed = section(ExpansionState::Collapsed, Some(&proposals), &taps);
    if let Some(explicit) = explicit {
        collapsed = collapsed.text_direction(explicit);
    }
    t.replace_root(Constrain::new(constraints).child(Directionality::new(ambient, collapsed)));
    let lines = indicator_lines(&mut t);
    if has_room {
        assert_eq!(lines.len(), 2);
        let dx = lines[0].1.x - lines[0].0.x;
        match explicit.unwrap_or(ambient) {
            TextDirection::Ltr => assert!(dx > 0.0, "collapsed LTR chevron points right"),
            TextDirection::Rtl => assert!(dx < 0.0, "collapsed RTL chevron points left"),
        }
    }
    if section_clip.width() == 0.0 {
        t.expect_finding(AuditRule::Unreachable, "the section was given no room");
    } else if section_clip.height() < 24.0 {
        t.expect_finding(
            AuditRule::ContentOverflow,
            "the section was given less than its header needs",
        );
    }
    t.finish();
}

/// The expanded header names the panel it controls, and the panel is a region
/// named by its header (WAI-ARIA's accordion pattern), so a screen reader can
/// move from the button to what it opened.
#[test]
pub(crate) fn disclosure_header_controls_its_labelled_panel() {
    let taps = Rc::new(Cell::new(0));
    let mut t = shown(section(ExpansionState::Expanded, None, &taps));
    let header = header_node(&mut t);
    let tree = t.platform().accessibility_tree();
    let panel = tree
        .find(flui_testing::a11y::Role::Region)
        .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
    let header = tree
        .nodes()
        .find(|node| node.id() == header)
        .expect("the header is published");
    assert_eq!(
        header.raw().controls(),
        &[panel.id()],
        "{}",
        tree.describe()
    );
    assert_eq!(
        panel.raw().labelled_by(),
        &[header.id()],
        "{}",
        tree.describe()
    );
    t.expect_finding(AuditRule::NoKeyboard, BODY_TAP);
    t.finish();
}
