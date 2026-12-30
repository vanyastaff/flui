//! The rule `no_alternative` over real widgets (ADR-0596 §2, §3): which of their gestures it finds, and what it takes
//! for another way.

use std::rc::Rc;

use flui_foundation::geometry::Axis;
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::{GestureArena, LongPressGestureRecognizer};
use flui_objects::MainAxisSize;
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_protocol::audit::AuditRule;
use flui_testing::scenario::Tester;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::prelude::SemanticsRole;
use flui_widgets::{
    AbsorbPointer, Center, ColoredBox, Column, Disclosure, DragSlot, EditableText, ExpansionState,
    FieldLines, GestureDetector, GestureRecognizerFactory, IgnorePointer, InteractiveViewer,
    ListView, Listener, Offstage, RawGestureDetector, RecognizerContext, ReorderableList,
    Scrollbar, SelectionArea, Semantics, SizedBox, Stack, Text, TextEditingController,
    TransformSlot,
};

/// What a detector that drags along `axis` and does nothing of it is.
fn dragged(axis: Axis) -> GestureDetector {
    let slot = match axis {
        Axis::Horizontal => DragSlot::horizontal(),
        Axis::Vertical => DragSlot::vertical(),
    };
    GestureDetector::new()
        .drag(slot.on_update(|_, _| {}))
        .child(Text::new("Card"))
}

/// Twenty rows of 50 whose first is `first`: more than the window shows.
fn list(first: fn() -> BoxedView) -> ListView {
    ListView::builder(20, 50.0, move |index| {
        Some(match index {
            0 => first(),
            _ => Text::new(format!("Row {index}")).boxed(),
        })
    })
}

fn reorderable(count: usize) -> BoxedView {
    ReorderableList::builder(
        count,
        |index| index,
        |item| Text::new(format!("Item {}", item.index())),
        |_, _| {},
    )
    .item_label(|index| format!("Item {index}"))
    .boxed()
}

fn field() -> EditableText {
    EditableText::new(
        TextEditingController::new(),
        FocusNode::with_debug_label("field"),
    )
    .semantic_label("Note")
}

fn viewer(configure: fn(InteractiveViewer) -> InteractiveViewer) -> BoxedView {
    let viewer = InteractiveViewer::new(crate::common::viewer_alternatives(), Text::new("Map"));
    Semantics::new()
        .label("Scene")
        .child(configure(viewer))
        .boxed()
}

fn card() -> BoxedView {
    dragged(Axis::Horizontal).boxed()
}

/// A card of 200 dragged to the side, under a cover of `side` in its middle.
fn covered(side: f64) -> BoxedView {
    let card = GestureDetector::new()
        .drag(DragSlot::horizontal().on_update(|_, _| {}))
        .child(
            Semantics::new()
                .container(true)
                .label("Card")
                .child(SizedBox::new(200.0, 200.0).child(ColoredBox::new(Color::WHITE))),
        );
    SizedBox::new(200.0, 200.0)
        .child(
            Stack::new(vec![
                card.boxed(),
                AbsorbPointer::new()
                    .child(SizedBox::new(side, side))
                    .boxed(),
            ])
            .alignment(Alignment::CENTER),
        )
        .boxed()
}

/// A long press the detector publishes nothing of: the recognizer is the application's own to mount.
struct Holds;

impl GestureRecognizerFactory for Holds {
    type Recognizer = LongPressGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<LongPressGestureRecognizer> {
        LongPressGestureRecognizer::builder(ctx.arena().clone()).build()
    }

    fn update(&self, _recognizer: &LongPressGestureRecognizer) {}
}

/// A listener with a recognizer of its own.
fn listening(told: fn(Listener) -> Listener) -> BoxedView {
    let holds = LongPressGestureRecognizer::builder(GestureArena::new()).build();
    // The listener does not own its recognizer: the closure keeps it.
    told(
        Listener::new()
            .recognizer(&holds)
            .on_pointer_down(move |_, _| {
                let _ = &holds;
            }),
    )
    .child(Text::new("Photo"))
    .boxed()
}

/// Each view, and what the rule says of it: the gestures of its one finding, or nothing.
#[test]
fn a_gesture_without_another_way_is_found_and_one_with_it_is_not() {
    type Mount = fn() -> BoxedView;
    let rows: [(&str, Mount, Option<&str>); 35] = [
        ("a bare drag", card, Some("horizontal drag")),
        (
            "a row swiped to the side in a list that scrolls down",
            || list(card).boxed(),
            Some("horizontal drag"),
        ),
        (
            "a row dragged the way its list scrolls",
            || list(|| dragged(Axis::Vertical).boxed()).boxed(),
            None,
        ),
        ("a list", || list(|| Text::new("Row").boxed()).boxed(), None),
        (
            "a list that all shows",
            || {
                ListView::builder(2, 50.0, |index| {
                    (index < 2).then(|| Text::new("Row").boxed())
                })
                .boxed()
            },
            None,
        ),
        (
            "a list with its bar",
            || {
                Scrollbar::new(list(|| Text::new("Row").boxed()))
                    .thumb_visibility(true)
                    .boxed()
            },
            None,
        ),
        (
            "a drag in a list whose row offers it as a command",
            || {
                list(|| {
                    Semantics::new()
                        .container(true)
                        .custom_action("Archive", |_| {})
                        .child(dragged(Axis::Horizontal))
                        .boxed()
                })
                .boxed()
            },
            None,
        ),
        (
            "a drag in a list a command stands around",
            || {
                Semantics::new()
                    .container(true)
                    .custom_action("Archive", |_| {})
                    .child(list(card))
                    .boxed()
            },
            Some("horizontal drag"),
        ),
        (
            "a drag in the body of a disclosure",
            || {
                Disclosure::new(
                    ExpansionState::Expanded,
                    Text::new("Details"),
                    dragged(Axis::Horizontal),
                )
                .on_changed(|_, _| {})
                .boxed()
            },
            Some("horizontal drag"),
        ),
        (
            "a slider drawn by hand that steps",
            || {
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::Slider)
                    .label("Volume")
                    .on_focus(|_| {})
                    .on_increment(|_| {})
                    .on_decrement(|_| {})
                    .child(dragged(Axis::Horizontal))
                    .boxed()
            },
            None,
        ),
        (
            "a pinch",
            || {
                GestureDetector::new()
                    .transform(TransformSlot::new().on_update(|_, _| {}))
                    .child(Text::new("Photo"))
                    .boxed()
            },
            Some("horizontal drag, vertical drag, gesture of several fingers"),
        ),
        (
            "a double tap of what a tap presses",
            || {
                GestureDetector::new()
                    .on_double_tap(|_| {})
                    .child(
                        Semantics::new()
                            .container(true)
                            .role(SemanticsRole::Button)
                            .label("Photo")
                            .on_focus(|_| {})
                            .on_click(|_| {})
                            .child(SizedBox::new(80.0, 48.0).child(ColoredBox::new(Color::WHITE))),
                    )
                    .boxed()
            },
            Some("double tap"),
        ),
        (
            "a long press",
            || {
                GestureDetector::new()
                    .on_long_press(|_| {})
                    .child(Text::new("Photo"))
                    .boxed()
            },
            None,
        ),
        (
            "a drag that is the point of it",
            || {
                dragged(Axis::Horizontal)
                    .essential_gestures("freehand drawing")
                    .boxed()
            },
            None,
        ),
        (
            "a drag in one that is the point of it",
            || {
                GestureDetector::new()
                    .drag(DragSlot::vertical().on_update(|_, _| {}))
                    .essential_gestures("freehand drawing")
                    .child(card())
                    .boxed()
            },
            Some("horizontal drag"),
        ),
        (
            "a drag of what is disabled",
            || {
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::Button)
                    .label("Save")
                    .enabled(false)
                    .child(dragged(Axis::Horizontal))
                    .boxed()
            },
            None,
        ),
        (
            "a drag no pointer comes to",
            || IgnorePointer::new().child(card()).boxed(),
            None,
        ),
        (
            "a drag that is not shown",
            || {
                Column::new((
                    Text::new("Shown"),
                    Offstage::new().offstage(true).child(card()),
                ))
                .boxed()
            },
            None,
        ),
        (
            "a drag that something else does",
            || {
                dragged(Axis::Horizontal)
                    .gestures_offered_by("the menu button")
                    .boxed()
            },
            None,
        ),
        (
            "a field that is off",
            || {
                Column::new((
                    field().enabled(false),
                    field().lines(FieldLines::many(4..=4)).enabled(false),
                ))
                .boxed()
            },
            None,
        ),
        (
            "a field of several lines",
            || field().lines(FieldLines::many(4..=4)).boxed(),
            None,
        ),
        (
            "a drag around what is disabled",
            || {
                GestureDetector::new()
                    .drag(DragSlot::horizontal().on_update(|_, _| {}))
                    .child(
                        Semantics::new()
                            .container(true)
                            .role(SemanticsRole::Button)
                            .label("Save")
                            .enabled(false)
                            .child(SizedBox::new(80.0, 48.0).child(ColoredBox::new(Color::WHITE))),
                    )
                    .boxed()
            },
            Some("horizontal drag"),
        ),
        (
            "a drag that holds two elements, named by the one around them",
            || {
                Center::new()
                    .child(
                        Semantics::new().container(true).label("Both").child(
                            GestureDetector::new()
                                .drag(DragSlot::horizontal().on_update(|_, _| {}))
                                .child(
                                    Column::new((
                                        Semantics::new().container(true).child(Text::new("One")),
                                        Semantics::new().container(true).child(Text::new("Two")),
                                    ))
                                    .main_axis_size(MainAxisSize::Min),
                                ),
                        ),
                    )
                    .boxed()
            },
            Some("horizontal drag"),
        ),
        (
            "a drag covered in the middle",
            || covered(80.0),
            Some("horizontal drag"),
        ),
        ("a drag covered whole", || covered(200.0), None),
        (
            "a long press nothing publishes",
            || {
                RawGestureDetector::new()
                    .recognizer(Holds)
                    .child(Text::new("Photo"))
                    .boxed()
            },
            Some("long press"),
        ),
        (
            "a long press nothing publishes, that is the point of it",
            || {
                RawGestureDetector::new()
                    .recognizer(Holds)
                    .essential_gestures("the time it is held is the answer")
                    .child(Text::new("Photo"))
                    .boxed()
            },
            None,
        ),
        (
            "a long press nothing publishes, that something else does",
            || {
                RawGestureDetector::new()
                    .recognizer(Holds)
                    .gestures_offered_by("the menu button")
                    .child(Text::new("Photo"))
                    .boxed()
            },
            None,
        ),
        (
            "an area whose text is selected, over what stands apart",
            || {
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::Pane)
                    .child(SelectionArea::new(Column::new((
                        Semantics::new().container(true).child(Text::new("One")),
                        Semantics::new().container(true).child(Text::new("Two")),
                    ))))
                    .boxed()
            },
            None,
        ),
        (
            "a listener with a recognizer",
            || listening(|it| it),
            Some("long press"),
        ),
        (
            "a listener whose gesture is the point of it",
            || listening(|it| it.essential_gestures("the time it is held is the answer")),
            None,
        ),
        ("a reorderable list", || reorderable(3), None),
        ("a reorderable list of one", || reorderable(1), None),
        ("a viewer", || viewer(|it| it), None),
        (
            "a viewer that does not scale",
            || viewer(|it| it.scale_enabled(false)),
            None,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, mount, expected) in rows {
        let mut t = Tester::mount(mount());
        let report = match t.try_audit(&[AuditRule::NoAlternative]) {
            Ok(report) => report,
            Err(flui_testing::scenario::TestError::AuditFailed { report, .. }) => *report,
            Err(error) => panic!("{name}: {error}"),
        };
        assert_eq!(report.checked, [AuditRule::NoAlternative], "{name}");
        let found: Vec<&str> = report
            .findings
            .iter()
            .map(|finding| finding.detail.as_str())
            .collect();
        let is_as_told = match expected {
            None => found.is_empty(),
            Some(gestures) => {
                matches!(*found, [one] if one.contains(&format!("takes a {gestures}")))
            }
        };
        if !is_as_told {
            wrong.push(format!("{name}: {found:#?}"));
        }
        if !found.is_empty() {
            t.expect_finding(AuditRule::NoAlternative, "it is what the row shows");
        }
        t.finish();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a row's drag tells follows the list: the row that is left alone has no command to move it, and
/// no gesture to tell of either.
#[test]
fn the_row_a_list_is_left_with_tells_no_gesture() {
    let mut t = Tester::mount(reorderable(3));
    for count in [1, 3, 1] {
        t.replace_root(reorderable(count));
        t.settle();
        let report = t
            .try_audit(&[AuditRule::NoAlternative])
            .unwrap_or_else(|error| panic!("a list of {count}: {error}"));
        assert_eq!(report.checked, [AuditRule::NoAlternative]);
    }
    t.finish();
}
