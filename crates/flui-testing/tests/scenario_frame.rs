//! What only the in-process connection has (ADR-0400 §4): a frame read through types, a
//! `Gesture` sent as it was built, a host with no agent, and a measured window over the tester's
//! own steps.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animatable as _, Animation, AnimationController, Tween};
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::inspect::Inspect as _;
use flui_interaction::pointer::{HitTestBehavior, PointerDispatch};
use flui_objects::{RenderConstrainedBox, RenderPadding, RenderParagraph, TranslationFraction};
use flui_painting::{Alignment, DrawOp, paint::Paint, styling::Color};
use flui_platform::EventTime;
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::input::ActionSequence;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_rendering::layout::Mounted;
use flui_semantics::SemanticsRole;
use flui_testing::FrameReport;
use flui_testing::fixture::SharedSignal;
use flui_testing::heap::{CountingAllocator, HeapCounts};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::perf::measure;
use flui_testing::scenario::gesture::{
    Gesture, GestureError, Keys, Pointer, Trackpad, Wheel, tap_at,
};
use flui_testing::scenario::{FRAME, HeldPointer, TestError, TestWindow, Tester, find, matcher};
use flui_view::prelude::*;
use flui_view::{BoxedView, EventContext};
use flui_widgets::{
    Align, Center, ColoredBox, Column, CustomPaint, GestureDetector, Listener, Opacity, Padding,
    RepaintBoundary, Row, ScrollController, ScrollView as _, Semantics, SingleChildScrollView,
    SizedBox, SlideTransition, Text, Transform, TransformSlot,
};

/// A group the test finds by `id`, around `child`.
fn group(id: &str, child: impl IntoView) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Group)
        .identifier(id)
        .child(child)
        .into_view()
        .boxed()
}

/// `rect` in the window's logical pixels, as the protocol reports one.
fn logical(rect: Rect) -> LogicalRect {
    LogicalRect::new(rect.min.x, rect.min.y, rect.width(), rect.height())
}

/// A typed read at an element selects the render object of its type at or under it, and copies
/// its geometry out: its size, and its bounds in the window, which are the bounds the agent
/// reports for the element.
///
/// Fails if the selection starts above the element or below it, if the offset in the parent is
/// lost, if the bounds are not mapped into the window, or if the size is read off another node.
#[test]
fn a_typed_read_copies_the_geometry_of_the_render_object_under_the_element() {
    let mut t = Tester::mount(Center::new().child(group(
        "pad",
        Padding::all(10.0).child(SizedBox::new(40.0, 30.0)),
    )));
    let shown = t.rect(&find::id("pad"));
    let mut frame = t.frame();
    let padding = frame
        .geometry::<Mounted<RenderPadding>>(&find::id("pad"))
        .expect("one padding under the group");
    assert_eq!(padding.size, Some(Size::new(60.0, 50.0)));
    let bounds = padding.rect().expect("a laid-out box has bounds");
    assert_eq!(logical(bounds), shown);
    let child = frame
        .geometry::<Mounted<RenderConstrainedBox>>(&find::id("pad"))
        .expect("one sized box under the group");
    assert_eq!(child.size, Some(Size::new(40.0, 30.0)));
    assert_eq!(
        child.offset,
        Offset::new(10.0, 10.0),
        "the child sits past the padding in its parent"
    );
    assert_eq!(
        child.rect().map(logical),
        Some(LogicalRect::new(shown.x + 10.0, shown.y + 10.0, 40.0, 30.0)),
        "the child's bounds are placed in the window, past the padding"
    );
    t.finish();
}

/// A read of one render object names how many it found where it found another number: none at
/// the element, several in the frame; a read of all of them lists each in tree order.
///
/// Fails if a read of one takes the first of several, or passes on none, or if a read at an
/// element reads past it: the frame holds a padding, and none is at the element.
#[test]
fn a_typed_read_of_one_names_how_many_it_found() {
    let mut t = Tester::mount(Center::new().child(Column::new((
        Text::new("one"),
        group("two", Text::new("two")),
        Padding::all(4.0).child(Text::new("three")),
    ))));
    let mut frame = t.frame();
    assert_eq!(frame.render_all::<RenderParagraph>().len(), 3);
    let several = frame.only::<RenderParagraph>();
    assert!(
        matches!(
            several,
            Err(TestError::RenderObjectCount {
                found: 3,
                find: None,
                ..
            })
        ),
        "{several:?}"
    );
    drop(several);
    let none = frame.geometry::<Mounted<RenderPadding>>(&find::id("two"));
    assert!(
        matches!(
            none,
            Err(TestError::RenderObjectCount {
                found: 0,
                find: Some(_),
                ..
            })
        ),
        "{none:?}"
    );
    drop(none);
    t.finish();
}

/// `Frame::read` hands the one render object of its type to a function and returns the value it
/// copies out, here the text a paragraph lays out.
///
/// Fails if the read is handed another paragraph than the one under the element.
#[test]
fn a_read_copies_a_field_of_the_render_object_under_the_element() {
    let mut t = Tester::mount(Center::new().child(Row::new((
        group("first", Text::new("left")),
        group("second", Text::new("right")),
    ))));
    let shown = t
        .frame()
        .read::<RenderParagraph, String>(&find::id("second"), |paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(flui_painting::typography::InlineSpan::to_plain_text)
                .to_string()
        })
        .expect("one paragraph under the group");
    assert_eq!(shown, "right");
    t.finish();
}

/// Paints a rectangle of its colour over its whole size.
#[derive(Debug)]
struct Swatch(Color);

impl CustomPainter for Swatch {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        ctx.canvas().draw_rect(
            Rect::from_origin_size(Point::ZERO, size),
            &Paint::fill(self.0),
        );
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }

    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        None
    }
}

/// The colours of the rectangles in `commands`, in paint order.
fn colors<'a>(commands: impl IntoIterator<Item = &'a flui_painting::DrawCommandBuf>) -> Vec<Color> {
    commands
        .into_iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Some(paint.color),
            _ => None,
        })
        .collect()
}

/// The draw commands at an element are what it and the render objects under it painted, a
/// sibling's left out; the frame's draw list holds both, and the layers outline the scene.
///
/// Fails if the selection reads the whole scene, or misses the painter under the element.
#[test]
fn draw_commands_read_the_elements_painting_and_leave_a_siblings_out() {
    let red = Color::rgb(200, 0, 0);
    let blue = Color::rgb(0, 0, 200);
    let mut t = Tester::mount(
        Center::new().child(Row::new((
            group(
                "red",
                CustomPaint::new()
                    .painter(Swatch(red))
                    .size(Size::new(20.0, 20.0)),
            ),
            group(
                "blue",
                CustomPaint::new()
                    .painter(Swatch(blue))
                    .size(Size::new(20.0, 20.0)),
            ),
        ))),
    );
    let mut frame = t.frame();
    let at_blue = frame
        .draw_commands(&find::id("blue"))
        .expect("the group is a render object's");
    assert_eq!(colors(&at_blue), [blue]);
    let whole = frame.draw_list();
    assert_eq!(colors(&whole), [red, blue]);
    let layers = frame.layers();
    assert!(
        layers.kinds().any(|kind| kind == "Picture"),
        "the scene's outline:\n{layers}"
    );
    t.finish();
}

/// A layer without a read of its own is read through a closure, each layer once and in the order of
/// the outline.
#[test]
fn a_frame_hands_each_layer_to_a_closure_depth_first() {
    use flui_layer::Layer;

    let mut t =
        Tester::mount(Center::new().child(Opacity::new(0.5).child(
            Transform::scale(2.0, 3.0).child(RepaintBoundary::new().child(Text::new("a"))),
        )));
    let frame = t.frame();
    let kinds = frame.read_layers(|layer| Some(layer.kind()));
    assert_eq!(kinds, frame.layers().kinds().collect::<Vec<_>>());
    let scales = frame.read_layers(|layer| match layer {
        Layer::Transform(layer) => Some(layer.transform().m[0]),
        _ => None,
    });
    assert_eq!(scales, [2.0]);
    // The tree itself says which layer stands under which.
    let tree = frame.layer_tree().expect("a scene was presented");
    let within = |id, kind: &str| {
        tree.children(id)
            .unwrap_or_default()
            .iter()
            .copied()
            .find(|child| {
                tree.layer(*child)
                    .is_some_and(|layer| layer.kind_name() == kind)
            })
            .unwrap_or_else(|| panic!("a {kind} layer stands here"))
    };
    let faded = within(tree.root(), "Opacity");
    let _scaled = within(faded, "Transform");
    t.finish();
}

/// The transform layers of the presented scene: one per painted transform, its matrix as the
/// render object pushed it, and none for a scene without one.
///
/// Fails if `Frame::transforms` reads another frame's scene or drops a layer.
#[test]
fn the_frame_reads_the_matrix_of_each_transform_layer() {
    let mut t = Tester::mount(
        Center::new().child(Transform::scale(2.0, 3.0).child(SizedBox::new(10.0, 10.0))),
    );
    let matrices = t.frame().transforms();
    let [matrix] = matrices.as_slice() else {
        panic!("one transform layer, got {matrices:?}");
    };
    assert_eq!((matrix.m[0], matrix.m[5]), (2.0, 3.0));
    t.replace_root(Center::new().child(SizedBox::new(10.0, 10.0)));
    assert_eq!(t.frame().transforms(), Vec::<Matrix4>::new());
    t.finish();
}

/// A long press held for a stated time: the long-press deadline runs on the test's clock, so a
/// press released before it is no long press and one held past it is.
///
/// Fails if a gesture's hold is not played as a pause between the press and the release.
#[test]
fn a_gesture_held_past_the_long_press_delay_is_a_long_press_and_one_held_short_is_not() {
    let fired = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&fired);
    let mut t = Tester::mount(
        Center::new().child(group(
            "press",
            GestureDetector::new()
                .on_long_press(move |_ctx| counted.set(counted.get() + 1))
                .behavior(HitTestBehavior::Opaque)
                .child(SizedBox::new(40.0, 30.0)),
        )),
    );
    let at = t.rect(&find::id("press")).center();
    let press = |hold| {
        Gesture::new()
            .pointer(Pointer::touch(at).down().hold(hold).up())
            .build()
    };
    t.perform(&press(Duration::from_millis(300)));
    assert_eq!(
        fired.get(),
        0,
        "a press released at 300 ms is no long press"
    );
    t.perform(&press(Duration::from_millis(550)));
    assert_eq!(fired.get(), 1, "a press held for 550 ms is a long press");
    t.finish();
}

/// A gesture refuses a press it leaves down and a release of a press it did not make, so no
/// contact stays with the window's driver lease past the step. A key may stay down: the lease
/// keeps it on a tester with an agent, and a tester without one refuses the gesture when it is
/// performed. A sequence the protocol's plan refuses is refused by the builder, before any path
/// plays it, a pinch or a pan split into more steps than a sequence plays among them, and one
/// split into no steps is one step.
#[test]
fn a_gesture_refuses_an_unpaired_press_or_release() {
    let at = LogicalPoint::new(10.0, 10.0);
    assert!(matches!(
        Gesture::new()
            .pointer(
                Pointer::touch(at)
                    .down()
                    .move_by(5.0, 0.0, Duration::from_millis(32))
            )
            .try_build(),
        Err(GestureError::LeftDown { pointer: 0, .. })
    ));
    assert!(matches!(
        Gesture::new()
            .pointer(Pointer::mouse(at).down().up())
            .pointer(Pointer::mouse(at).up())
            .try_build(),
        Err(GestureError::NotPressed { pointer: 1, .. })
    ));
    assert!(
        Gesture::new()
            .pointer(Pointer::touch(at).down().cancel())
            .try_build()
            .is_ok(),
        "a cancel ends the contact"
    );
    let too_many = (0..=flui_protocol::input::MAX_SOURCES)
        .fold(Gesture::new(), |gesture, _| {
            gesture.pointer(Pointer::touch(at).down().up())
        })
        .try_build();
    assert!(
        matches!(too_many, Err(GestureError::Plan(_))),
        "a sequence the protocol's plan refuses is refused when it is built: {too_many:?}"
    );
    for (name, split) in [
        ("pinch", Trackpad::at(at).pinch_in(2.0, u32::MAX)),
        ("pan", Trackpad::at(at).pan_in(0.0, 10.0, u32::MAX)),
    ] {
        let refused = Gesture::new().trackpad(split).try_build();
        assert!(
            matches!(refused, Err(GestureError::Plan(_))),
            "a {name} split into more steps than a sequence plays is refused, not built: \
             {refused:?}"
        );
    }
    for (name, split, one) in [
        (
            "pinch",
            Trackpad::at(at).pinch_in(2.0, 0),
            Trackpad::at(at).pinch(2.0),
        ),
        (
            "pan",
            Trackpad::at(at).pan_in(0.0, 10.0, 0),
            Trackpad::at(at).pan(0.0, 10.0),
        ),
    ] {
        assert_eq!(split, one, "a {name} split into no steps is one step");
    }
}

/// `tap_at` is one touch contact, not a mouse, that moves to the point, goes down there and
/// lifts, Flutter's `tapAt`.
///
/// Fails if `tap_at` taps with another device, at another point, with another button, or leaves
/// the contact down.
#[test]
fn tap_at_is_one_touch_contact_down_and_up_at_its_point() {
    use flui_protocol::input::{InputSource, PointerAction, PointerButton, PointerDevice};

    let at = LogicalPoint::new(12.0, 34.0);
    let sequence = tap_at(at);
    let [
        InputSource::Pointer {
            device, actions, ..
        },
    ] = sequence.sources.as_slice()
    else {
        panic!("a tap is one pointer source: {sequence:?}");
    };
    assert_eq!(*device, PointerDevice::Touch, "a tap is a touch contact");
    assert_eq!(
        actions.as_slice(),
        [
            PointerAction::Move {
                to: at,
                duration_ms: 0,
                pressure: None,
            },
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
            PointerAction::Up {
                button: PointerButton::Primary,
            },
        ],
        "the contact moves to the point, goes down and lifts there"
    );
}

/// A finite point past the plan's range is refused where the tap is built.
///
/// Fails if `tap_at` builds a sequence no path can play.
#[test]
#[should_panic(expected = "the gesture cannot be built")]
fn tap_at_refuses_a_point_past_the_plans_range() {
    let past_the_range = flui_protocol::input::MAX_COORDINATE * 2.0;
    let _refused = tap_at(LogicalPoint::new(past_the_range, 0.0));
}
/// A pen is a device of its own, and `through` reports each of its points a frame after the one
/// before and leaves the pointer at the last of them, so a move by an offset starts there. A
/// path through no points stays where it was. With no agent the points keep their frame: the
/// host stamps each at its instant of the sequence, where the agent plays a tick a frame.
///
/// Fails if a pen path plays as another device, if `through` spaces its points otherwise than a
/// frame apart on either depth, or if a move by an offset after it starts where the path began.
#[test]
fn a_pen_path_through_points_reports_each_a_frame_apart_and_ends_at_the_last() {
    let path = || {
        Gesture::new()
            .pointer(
                Pointer::pen(LogicalPoint::new(10.0, 10.0))
                    .down()
                    .through(&[])
                    .move_by(0.0, 5.0, FRAME)
                    .through(&[LogicalPoint::new(10.0, 20.0), LogicalPoint::new(10.0, 40.0)])
                    .move_by(5.0, 0.0, FRAME)
                    .up(),
            )
            .build()
    };
    let lines = |seen: &[Seen]| -> Vec<String> {
        seen.iter()
            .map(|(line, _)| line.clone())
            .collect::<Vec<String>>()
    };
    let gaps = |seen: &[Seen]| -> Vec<Duration> {
        seen.windows(2)
            .map(|pair| Duration::from_nanos(pair[1].1.as_nanos() - pair[0].1.as_nanos()))
            .collect::<Vec<Duration>>()
    };
    let expected = [
        "down pen (10, 10)",
        "move pen (10, 15)",
        "move pen (10, 20)",
        "move pen (10, 40)",
        "move pen (15, 40)",
        "up pen (15, 40)",
    ];

    let log = Rc::new(RefCell::new(Vec::<Seen>::new()));
    let mut t = Tester::mount(pointer_log(&log));
    t.perform(&path());
    let seen = log.borrow_mut().drain(..).collect::<Vec<Seen>>();
    assert_eq!(lines(&seen), expected);
    assert_eq!(
        gaps(&seen),
        [FRAME; 5],
        "each point of the path is a frame after the one before"
    );
    t.finish();

    let log = Rc::new(RefCell::new(Vec::<Seen>::new()));
    let mut t = Tester::mount_unobserved(pointer_log(&log), TestWindow::default());
    t.perform(&path());
    let seen = log.borrow_mut().drain(..).collect::<Vec<Seen>>();
    assert_eq!(lines(&seen), expected, "with no agent");
    assert_eq!(
        gaps(&seen),
        [Duration::ZERO, FRAME, FRAME, FRAME, FRAME],
        "with no agent a move is stamped at the start of its frame, the first with the press"
    );
    t.finish();
}

/// Shows the number a test sets, as text.
#[derive(Clone, StatefulView)]
struct NumberText {
    number: SharedSignal<u32>,
}

struct NumberTextState {
    number: Signal<u32>,
}

impl StatefulView for NumberText {
    type State = NumberTextState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NumberTextState {
            number: self.number.bind(ctx),
        }
    }
}

impl ViewState<NumberText> for NumberTextState {
    fn build(&self, _view: &NumberText, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.number.get(ctx).to_string())
    }
}

/// A frame's report counts that frame alone: the one of a change says what it built and painted,
/// and the idle one after it says nothing.
#[test]
fn a_frames_report_counts_that_frame_alone() {
    let number = SharedSignal::new(0);
    let number_text = NumberText {
        number: number.clone(),
    };
    let mut t = Tester::mount_unobserved(number_text, TestWindow::default());
    t.pump();

    number.set(1);
    t.pump();
    let changed = t.frame().report().clone();
    assert!(changed.build.elements_built >= 1, "{changed:#?}");
    assert_eq!(changed.pipeline.frames_produced, 1, "{changed:#?}");
    assert!(changed.pipeline.nodes_painted >= 1, "{changed:#?}");
    assert_eq!(changed.scene.damage_rects, 1, "{changed:#?}");

    t.pump();
    let idle = t.frame().report().clone();
    assert_eq!(idle.build.elements_built, 0, "{idle:#?}");
    assert_eq!(idle.build.builds_run, 0, "{idle:#?}");
    assert_eq!(idle.pipeline.frames_produced, 0, "{idle:#?}");
    assert_eq!(idle.scene.damage_rects, 0, "{idle:#?}");
    t.finish();
}

/// What one changed frame of `NumberText` costs on a bare [`HeadlessHost`]: the frame's report,
/// counted inside a perf window.
fn host_report() -> FrameReport {
    let number = SharedSignal::new(0);
    let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600));
    let number_text = NumberText {
        number: number.clone(),
    };
    host.attach(&number_text)
        .expect("a fresh window takes a root");
    for _ in 0..2 {
        let _outcome = host.pump(FRAME);
    }
    number.set(1);
    let (report, _cost) = measure(|| host.pump_reported(FRAME));
    report
}

/// A tester with no agent counts what the host under it counts of a frame: the same change of the
/// same tree costs the same frame counters in each, the perf files' keys (ADR-0396), so a scenario
/// may be driven by either.
///
/// Fails if the frame's report is not kept for the pump the window measured, or if the tester's
/// pump does other work than the host's frame.
#[test]
fn a_tester_counts_a_frame_as_the_host_under_it_does() {
    let expected = host_report();
    assert!(
        expected.build.builds_run > 0 && expected.pipeline.nodes_laid_out > 0,
        "the change rebuilds and lays out: {expected:?}"
    );

    let number = SharedSignal::new(0);
    let mut t = Tester::mount_unobserved(
        NumberText {
            number: number.clone(),
        },
        TestWindow::default(),
    );
    t.pump();
    number.set(1);
    let window = t.measure(|t| t.pump());
    let measured = t.frame().report().clone();
    assert_eq!(measured.counters(), expected.counters());
    assert_eq!(
        window
            .report()
            .expect("a headless window reads its totals")
            .counters(),
        measured.counters(),
        "a window of one pump reports that pump's frame"
    );
    t.finish();
}

/// A paragraph laid out at the width a test sets, whose text names that width: a painter laid
/// out again at a new width with the same text breaks its shaping into lines again instead of
/// shaping, so each width here has its own text, and shapes.
#[derive(Clone, StatefulView)]
struct Wrapped {
    width: SharedSignal<u32>,
}

struct WrappedState {
    width: Signal<u32>,
}

impl StatefulView for Wrapped {
    type State = WrappedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WrappedState {
            width: self.width.bind(ctx),
        }
    }
}

impl ViewState<Wrapped> for WrappedState {
    fn build(&self, _view: &Wrapped, ctx: &dyn BuildContext) -> impl IntoView {
        let width = self.width.get(ctx);
        Center::new().child(
            SizedBox::new(f64::from(width), 200.0).child(Text::new(format!(
                "A paragraph long enough to wrap at the width it is laid out at, {width}."
            ))),
        )
    }
}

/// The paragraphs a frame shapes are its report's `paragraphs_shaped`: laid out at two widths
/// the paragraph shapes twice, and laid out at a width whose layout the text context keeps (the
/// third layout at one width, since a layout is kept on its second) it shapes none.
///
/// Fails if the report does not read the UI runtime's text context, or counts a layout the shape
/// cache served.
#[test]
fn a_frame_counts_the_paragraphs_it_shapes() {
    let width = SharedSignal::new(200);
    let mut t = Tester::mount_unobserved(
        Wrapped {
            width: width.clone(),
        },
        TestWindow::default(),
    );
    let two_widths = t.measure(|t| {
        width.set(100);
        t.pump();
        width.set(200);
        t.pump();
    });
    let two_widths = two_widths
        .report()
        .expect("a headless window reads its totals");
    assert_eq!(
        two_widths.probes.paragraphs_shaped, 2,
        "laid out at 100 and again at 200: {two_widths:?}"
    );
    width.set(100);
    t.pump();
    assert_eq!(
        t.frame().report().probes.paragraphs_shaped,
        1,
        "the second layout at 100 is shaped, and kept"
    );
    width.set(200);
    t.pump();
    assert_eq!(
        t.frame().report().probes.paragraphs_shaped,
        0,
        "the third layout at 200 shares the kept one"
    );
    t.finish();
}

/// The height of a [`HoverRow`].
const HOVER_ROW_HEIGHT: f64 = 20.0;

/// A row that shades itself while the mouse is over it: its region's enter and exit write a
/// signal of its own that its build reads, so an enter or an exit rebuilds this row alone.
#[derive(Clone, StatefulView)]
struct HoverRow;

struct HoverRowState {
    hovered: flui_view::Signal<bool>,
}

impl StatefulView for HoverRow {
    type State = HoverRowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HoverRowState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<HoverRow> for HoverRowState {
    fn build(&self, _view: &HoverRow, ctx: &dyn BuildContext) -> impl IntoView {
        let hovered = self.hovered;
        let shade = if hovered.get(ctx) {
            Color::rgb(70, 110, 150)
        } else {
            Color::rgb(40, 80, 120)
        };
        flui_widgets::MouseRegion::new()
            .on_enter(move |ctx, _pointer, _position| hovered.set(ctx, true))
            .on_exit(move |ctx, _pointer, _position| hovered.set(ctx, false))
            .child(SizedBox::new(f64::INFINITY, HOVER_ROW_HEIGHT).child(ColoredBox::new(shade)))
    }
}

/// Moves the mouse to the middle of hover row `row`, below the [`NumberText`] number at the top.
fn hover_row(
    t: &mut Tester<flui_testing::scenario::Headless<flui_testing::scenario::UnobservedWindow>>,
    row: usize,
) {
    let at = LogicalPoint::new(10.0, 100.0 + (row as f64 + 0.5) * HOVER_ROW_HEIGHT);
    t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
}

/// A measured window reports everything its steps ran: a pointer move over a list of hover rows
/// rebuilds the row it leaves and the row it enters in the frames the move runs, and hit-tests
/// the rows to deliver it, and the window's report shows both, while the frame report of the
/// last pump before it shows neither. A pump while the mouse rests over a row re-hit-tests it
/// after the frame, and its frame report counts those nodes.
///
/// Fails if the window's report is read from the last pump instead of the window's own totals,
/// if an action's frames or a delivery's hit test are left out of it, or if the resting
/// pointer's hit test after a frame is not counted.
#[test]
fn a_measured_window_reports_the_frames_and_hit_tests_of_its_steps() {
    let number = SharedSignal::new(0);
    let mut children = vec![
        SizedBox::new(f64::INFINITY, 100.0)
            .child(NumberText {
                number: number.clone(),
            })
            .into_view()
            .boxed(),
    ];
    children.extend((0..4).map(|_| HoverRow.into_view().boxed()));
    let mut t = Tester::mount_unobserved(Column::new(children), TestWindow::default());
    hover_row(&mut t, 0);
    t.pump();
    let last_pump = t.frame().report().clone();

    let moved = t.measure(|t| hover_row(t, 1));
    let window = moved.report().expect("a headless window reads its totals");
    assert_eq!(
        window.build.count(flui_view::RebuildReason::SignalChange),
        2,
        "the move rebuilt the row it left and the row it entered: {window:?}"
    );
    assert!(
        window.probes.hit_test_nodes_visited > 0,
        "the move's delivery hit-tested the rows: {window:?}"
    );
    assert_eq!(
        t.frame().report(),
        &last_pump,
        "an action leaves the frame report of the last pump"
    );
    assert_eq!(
        last_pump
            .build
            .count(flui_view::RebuildReason::SignalChange),
        0,
        "the pump before the window rebuilt no row: {last_pump:?}"
    );

    number.set(1);
    t.pump();
    let resting = t.frame().report().clone();
    assert_eq!(
        resting.build.count(flui_view::RebuildReason::SignalChange),
        1,
        "the frame rebuilt the number alone: {resting:?}"
    );
    assert!(
        resting.probes.hit_test_nodes_visited > 0,
        "the resting mouse is hit-tested again after the frame: {resting:?}"
    );
    t.finish();
}

/// `SharedSignal::set_if_changed` writes only a value that differs, before a view binds the
/// signal (the seed) and after (the signal, whose readers rebuild): it returns whether it wrote.
///
/// Fails if the comparison is inverted, if a differing value is not kept, or if an equal write
/// to the bound signal schedules its reader.
#[test]
fn set_if_changed_writes_only_a_different_value() {
    let number = SharedSignal::new(0);
    assert!(number.set_if_changed(1), "the seed takes a different value");
    assert_eq!(number.value(), 1);
    assert!(!number.set_if_changed(1), "an equal seed is not written");

    let mut t = Tester::mount_unobserved(
        NumberText {
            number: number.clone(),
        },
        TestWindow::default(),
    );
    t.pump();
    assert!(!number.set_if_changed(1), "an equal value is not written");
    t.pump();
    assert_eq!(
        t.frame().report().build.builds_run,
        0,
        "and schedules nobody"
    );
    assert!(number.set_if_changed(2), "a different value is written");
    assert_eq!(number.value(), 2);
    t.pump();
    assert!(
        t.frame().report().build.builds_run > 0,
        "and its reader rebuilds"
    );
    t.finish();
}

/// A view that binds the handle again keeps the value the test set: one remounted in place of
/// the first, and one mounted after the first was taken down.
#[test]
fn a_remounted_reader_keeps_the_value_the_test_set() {
    let number = SharedSignal::new(1);
    let mut t = Tester::mount(NumberText {
        number: number.clone(),
    });
    number.set(5);
    t.pump();
    t.expect(&find::text("5"), matcher::exists());

    t.replace_root(Center::new().child(NumberText {
        number: number.clone(),
    }));
    t.expect(&find::text("5"), matcher::exists());
    number.set(7);
    t.pump();
    t.expect(&find::text("7"), matcher::exists());

    t.replace_root(SizedBox::new(10.0, 10.0));
    t.replace_root(NumberText {
        number: number.clone(),
    });
    t.expect(&find::text("7"), matcher::exists());
    assert_eq!(number.value(), 7, "the test reads the new reader's signal");
    t.finish();
}

/// A panel of painted rows that a `SlideTransition` moves, over its own layer, and the
/// controller the test sets: a tick moves the layer and rebuilds nothing.
fn sliding_panel() -> (BoxedView, AnimationController) {
    let controller = AnimationController::builder(Duration::from_millis(300)).build();
    let position: Rc<dyn Animation<TranslationFraction>> = Rc::new(
        Tween::new(
            TranslationFraction::new(-1.0, 0.0),
            TranslationFraction::ZERO,
        )
        .animate(Rc::new(controller.clone()) as Rc<dyn Animation<f64>>),
    );
    let panel = Column::new(
        (0..30)
            .map(|_| {
                SizedBox::new(400.0, 20.0)
                    .child(ColoredBox::new(Color::rgb(40, 80, 120)))
                    .boxed()
            })
            .collect::<Vec<BoxedView>>(),
    );
    let app = Align::new(Alignment::TOP_LEFT)
        .child(RepaintBoundary::new().child(SlideTransition::new(position).child(panel)));
    (app.into_view().boxed(), controller)
}

/// `Tester::measure` counts what the application asks of the heap and none of what the tester
/// asks (ADR-0396 §1, ADR-0400 §4): a retained scene pumped with nothing due, for more steps than
/// the journal keeps, and an animation tick that moves a layer and rebuilds nothing each ask
/// nothing of it.
///
/// Fails if a step's journal line is written when the step begins, if the journal's storage
/// grows or is replaced inside the window, or if the report of a frame that built nothing is
/// made in fresh storage.
#[test]
fn measure_counts_no_allocation_of_the_testers_own_steps() {
    assert!(
        CountingAllocator::is_installed(),
        "the target counts what it asks of the heap"
    );
    let (app, controller) = sliding_panel();
    let mut t = Tester::mount_unobserved(app, TestWindow::default());
    // The first tick after the mount grows the buffers a moved subtree's pass keeps; the
    // measured one is the steady tick every later frame of the slide repeats.
    for value in [0.25, 0.375] {
        controller.set_value(value).expect("no build is running");
        t.pump();
    }

    let idle = t.measure(|t| {
        for _ in 0..100 {
            t.pump();
        }
    });
    assert_eq!(
        idle.cost().heap(),
        HeapCounts::default(),
        "100 pumps of a retained scene with nothing due"
    );

    let tick = t.measure(|t| {
        controller.set_value(0.5).expect("no build is running");
        t.pump();
    });
    let report = t.frame().report().clone();
    assert!(
        report.pipeline.frames_produced == 1 && report.build.builds_run == 0,
        "the tick presents a frame and rebuilds nothing: {report:?}"
    );
    assert_eq!(
        tick.cost().heap(),
        HeapCounts::default(),
        "a steady slide tick"
    );
    t.finish();
}

/// Frames that rebuild cost the same inside `Tester::measure` as the same frames of a bare host,
/// which keeps no report and no journal: the report the tester reads of each frame, and sums over
/// the two frames of each `pump_for`, takes nothing from the window (ADR-0396 §1).
///
/// Fails if a frame's report, or the sum of an advance's frames, is built in fresh storage, or
/// if a step's journal allocates.
#[test]
fn a_measured_rebuild_costs_the_tester_what_it_costs_a_bare_host() {
    assert!(
        CountingAllocator::is_installed(),
        "the target counts what it asks of the heap"
    );
    let frames = |number: &SharedSignal<u32>, pump: &mut dyn FnMut()| {
        for value in 1..=4 {
            number.set(value);
            pump();
        }
    };

    let number = SharedSignal::new(0);
    let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600));
    host.attach(&NumberText {
        number: number.clone(),
    })
    .expect("a fresh host takes a root");
    for _ in 0..2 {
        let _ = host.pump(FRAME);
    }
    // One rebuild before the measure in both: the first queueing of an element sizes the index
    // of the build reasons to its slot, which differs between the two trees (ADR-0549 §1).
    number.set(9);
    for _ in 0..2 {
        let _ = host.pump(FRAME);
    }
    let ((), bare) = measure(|| {
        frames(&number, &mut || {
            for _ in 0..2 {
                let _ = host.pump(FRAME);
            }
        });
    });
    assert!(bare.heap().allocations > 0, "a rebuild asks something");

    let number = SharedSignal::new(0);
    let mut t = Tester::mount_unobserved(
        NumberText {
            number: number.clone(),
        },
        TestWindow::default(),
    );
    t.pump();
    number.set(9);
    t.pump_for(FRAME * 2);
    let pumped = t.measure(|t| frames(&number, &mut || t.pump_for(FRAME * 2)));
    assert!(
        t.frame().report().build.builds_run > 0,
        "the last frame rebuilt: {:?}",
        t.frame().report()
    );
    assert_eq!(pumped.cost().heap(), bare.heap(), "four rebuilding frames");
    t.finish();
}

/// Keeps the handle of the window it is mounted in, so the test closes the window as the
/// application would.
#[derive(Clone, StatefulView)]
struct WindowKeeper(Rc<std::cell::RefCell<Option<flui_view::WindowHandle>>>);

struct WindowKept;

impl StatefulView for WindowKeeper {
    type State = WindowKept;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.0.borrow_mut() = ctx.window();
        WindowKept
    }
}

impl ViewState<WindowKeeper> for WindowKept {
    fn build(&self, _view: &WindowKeeper, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("open")
    }
}

/// A pump after the application closed its last window runs no frame and reports none: the
/// frame in which the window closes and every pump after it return, they do not panic, and the
/// test ends clean.
///
/// Fails if a pump reads the retired runtime, if the report of a frame with no window keeps
/// an earlier frame's counts, or if the end asks the closed window's agent to settle or audit.
#[test]
fn a_pump_after_the_last_window_closed_runs_no_frame_and_reports_none() {
    let kept = Rc::new(std::cell::RefCell::new(None));
    let mut t = Tester::mount(WindowKeeper(Rc::clone(&kept)));
    t.pump();
    let window = kept
        .borrow()
        .clone()
        .expect("the view was built in a window");
    window.request_close().expect("the window is open");
    t.pump();
    assert_eq!(
        t.frame().report(),
        &FrameReport::default(),
        "the frame in which the window closes presents nothing"
    );
    t.pump_for(Duration::from_millis(50));
    assert_eq!(t.frame().report(), &FrameReport::default());
    t.finish();
}

/// Each draw command is placed in the window through every layer above it: an opacity layer and
/// the padding inside it offset one swatch, a transform layer scales the other, and each
/// command's rectangle, carried by its transform, covers the bounds the agent reports for its
/// element. The scene's outline names those layers, each under the one that holds it.
///
/// Fails if a command keeps the space of its layer, if an offset or a transform above it is
/// dropped or applied twice, or if the outline loses a layer or its depth.
#[test]
fn draw_commands_are_placed_in_the_window_through_the_layers_above_them() {
    let red = Color::rgb(200, 0, 0);
    let blue = Color::rgb(0, 0, 200);
    let swatch = |color| {
        CustomPaint::new()
            .painter(Swatch(color))
            .size(Size::new(20.0, 20.0))
    };
    let mut t = Tester::mount(
        Center::new().child(Column::new((
            Opacity::new(0.5)
                .child(Padding::only(30.0, 0.0, 0.0, 0.0).child(group("faded", swatch(red)))),
            Transform::scale(2.0, 2.0).child(group("scaled", swatch(blue))),
        ))),
    );
    let faded = t.rect(&find::id("faded"));
    let scaled = t.rect(&find::id("scaled"));
    assert_eq!(
        (scaled.width, scaled.height),
        (40.0, 40.0),
        "the agent reports the scaled bounds"
    );
    let mut frame = t.frame();
    for (id, shown) in [("faded", faded), ("scaled", scaled)] {
        let drawn = frame
            .draw_commands(&find::id(id))
            .expect("the group is a render object's");
        let rects: Vec<_> = drawn
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, .. } => Some((command, rect)),
                _ => None,
            })
            .collect();
        let [(command, rect)] = rects[..] else {
            panic!("one rectangle under {id}: {drawn:?}");
        };
        assert_eq!(
            logical(command.transform.transform_rect(rect)),
            shown,
            "{id}'s rectangle is placed where the window shows its element"
        );
    }
    let layers = frame.layers();
    assert_eq!(
        layers.to_string(),
        "Offset\n  Opacity\n    Picture\n  Transform\n    Picture",
        "each swatch paints into a picture under its own opacity or transform layer"
    );
    t.finish();
}

/// Two contacts at once: the gesture plays both pointers' presses in the same tick, and each
/// lands on the detector under its own point.
///
/// Fails if the second pointer of a gesture is dropped, or if both play at the first one's point.
#[test]
fn a_gesture_with_two_contacts_taps_under_each_of_them() {
    let taps = Rc::new([Cell::new(0_u32), Cell::new(0_u32)]);
    let detector = |index: usize, id: &str| {
        let taps = Rc::clone(&taps);
        group(
            id,
            GestureDetector::new()
                .on_tap(move |_ctx| taps[index].set(taps[index].get() + 1))
                .behavior(HitTestBehavior::Opaque)
                .child(Text::new(id.to_owned())),
        )
    };
    let mut t = Tester::mount(Center::new().child(Row::new((
        detector(0, "left"),
        SizedBox::new(40.0, 30.0),
        detector(1, "right"),
    ))));
    let left = t.rect(&find::id("left")).center();
    let right = t.rect(&find::id("right")).center();
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(left).down().up())
            .pointer(Pointer::touch(right).down().up())
            .build(),
    );
    assert_eq!([taps[0].get(), taps[1].get()], [1, 1]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// Runs one animation of 300 ms from its mount: once, or repeating while it is mounted.
#[derive(Clone, StatefulView)]
struct Animating {
    repeat: bool,
    /// The controller, kept for the test to read.
    kept: Rc<std::cell::RefCell<Option<flui_animation::AnimationController>>>,
}

struct AnimatingState {
    controller: flui_animation::DrivenController,
    repeat: bool,
    kept: Rc<std::cell::RefCell<Option<flui_animation::AnimationController>>>,
}

impl StatefulView for Animating {
    type State = AnimatingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AnimatingState {
            controller: flui_animation::AnimationController::builder(Duration::from_millis(300))
                .build_on(None),
            repeat: self.repeat,
            kept: Rc::clone(&self.kept),
        }
    }
}

impl ViewState<Animating> for AnimatingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.controller
            .rebind(flui_view::environment::AnimationRegistryScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let controller = self.controller.controller();
        *self.kept.borrow_mut() = Some(controller.clone());
        if self.repeat {
            let _ = controller.repeat(flui_animation::RepeatMode::Restart);
        } else {
            let _ = controller.forward();
        }
    }

    fn build(&self, _view: &Animating, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("moving")
    }
}

/// A tester with no agent settles on its host's own list of causes: an animation of 300 ms
/// runs to its end on the virtual clock, and `freeze_at` at zero names it running.
///
/// Fails if the settle answers before the animation ends, or a zero freeze runs it.
#[test]
fn an_unobserved_settle_runs_an_animation_to_its_end() {
    use flui_animation::Animation as _;

    let kept = Rc::new(std::cell::RefCell::new(None));
    let mut t = Tester::mount_unobserved(
        Animating {
            repeat: false,
            kept: Rc::clone(&kept),
        },
        TestWindow::default(),
    );
    let value = || {
        kept.borrow()
            .as_ref()
            .map(flui_animation::AnimationController::value)
            .expect("the state kept its controller")
    };
    // The first frame starts the ticker; the value moves from the second on.
    t.pump();
    t.pump();
    let running = value();
    {
        let now = t.freeze_at(Duration::ZERO);
        assert!(
            !now.running().is_empty(),
            "the animation runs from the mount"
        );
    }
    assert_eq!(
        value().to_bits(),
        running.to_bits(),
        "a freeze at no time runs no frame"
    );
    assert!(value() < 1.0, "the animation has not ended at its start");
    drop(t.settle());
    assert!(
        (value() - 1.0).abs() < f64::EPSILON,
        "the settle ran the animation to its end: {}",
        value()
    );
    t.finish();
}

/// A repeating animation never settles: the settle of a tester with no agent fails naming it,
/// and `freeze_at` holds the frame at a stated instant with the animation named as running.
///
/// Fails if a settle passes while a cause runs, a freeze drops the causes it held through, or a
/// freeze at a later instant runs no frame.
#[test]
fn an_unobserved_repeating_animation_fails_a_settle_and_freezes_at_an_instant() {
    use flui_animation::Animation as _;

    let kept = Rc::new(std::cell::RefCell::new(None));
    let value = || {
        kept.borrow()
            .as_ref()
            .map(flui_animation::AnimationController::value)
            .expect("the state kept its controller")
    };
    let mut t = Tester::mount_unobserved(
        Animating {
            repeat: true,
            kept: Rc::clone(&kept),
        },
        TestWindow::default(),
    );
    let error = t
        .try_settle()
        .expect_err("a repeating animation keeps the window busy");
    let TestError::NotSettled { diagnosis, .. } = &error else {
        panic!("{error}");
    };
    assert!(
        !diagnosis.unsettled.is_empty(),
        "the failure names what keeps it busy: {error}"
    );
    drop(error);
    let before = value();
    let frozen = t.freeze_at(Duration::from_millis(150));
    assert!(
        !frozen.running().is_empty(),
        "the frame held names the animation"
    );
    drop(frozen);
    // Half a 300 ms cycle moves a repeating value whatever phase it was in.
    assert_ne!(
        value().to_bits(),
        before.to_bits(),
        "the freeze ran the clock to its instant"
    );
    t.finish_unchecked("the repeating animation is the subject of the test");
}

/// The middle of a default test window, where [`tap_counter`] lies.
const MIDDLE: LogicalPoint = LogicalPoint::new(400.0, 300.0);

/// A detector in the middle of the window that counts its taps in `taps`.
fn tap_counter(taps: &Rc<Cell<u32>>) -> impl IntoView + use<> {
    let taps = Rc::clone(taps);
    Center::new().child(
        GestureDetector::new()
            .on_tap(move |_ctx| taps.set(taps.get() + 1))
            .behavior(HitTestBehavior::Opaque)
            .child(SizedBox::new(40.0, 30.0)),
    )
}

/// A tester with no agent performs a gesture as host input on its clock: a tap on the detector
/// taps it once, and the test ends with its checks passing.
///
/// Fails if `perform` on a tester with no agent drops the input, or plays it with no frame
/// between the press and the release.
#[test]
fn an_unobserved_tester_performs_a_tap() {
    let taps = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount_unobserved(tap_counter(&taps), TestWindow::default());
    t.perform(&tap_at(MIDDLE));
    assert_eq!(taps.get(), 1, "the tap reached the detector once");
    t.finish();
}

/// One gesture performed with the window's agent and without it gives the same taps: two taps
/// a pause apart, and a stroke past the tap slop that taps nothing, played through the agent's
/// injection and through the host's rows, which one lowering makes.
///
/// Fails if either depth drops a tick, plays a pause as nothing, or counts the stroke as a tap.
#[test]
fn a_gesture_taps_alike_with_and_without_an_agent() {
    let gesture = || {
        Gesture::new()
            .pointer(
                Pointer::touch(MIDDLE)
                    .down()
                    .up()
                    .hold(Duration::from_millis(400))
                    .down()
                    .up()
                    .hold(Duration::from_millis(400))
                    .down()
                    .move_by(0.0, 60.0, Duration::from_millis(64))
                    .up(),
            )
            .build()
    };
    let observed = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(tap_counter(&observed));
    t.perform(&gesture());
    t.finish();
    let unobserved = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount_unobserved(tap_counter(&unobserved), TestWindow::default());
    t.perform(&gesture());
    t.finish();
    assert_eq!(
        [observed.get(), unobserved.get()],
        [2, 2],
        "the agent's injection and the host's rows tap alike"
    );
}

/// The window's answer a refusal carries: the error object of a [`TestError::Agent`].
fn answer_of(error: &TestError) -> ErrorObject {
    let TestError::Agent { error: answer, .. } = error else {
        panic!("a refusal is the window's answer: {error}");
    };
    answer.clone()
}

/// [`tap_counter`] under a listener, both counting into `heard`: a tap, each scroll signal and
/// each pan-zoom update delivered at the detector.
fn input_counter(heard: &Rc<Cell<u32>>) -> impl IntoView + use<> {
    let (signals, zooms) = (Rc::clone(heard), Rc::clone(heard));
    Listener::new()
        .behavior(HitTestBehavior::Opaque)
        .on_pointer_signal(
            move |_ctx: &mut EventContext<'_>, _dispatch: PointerDispatch<'_>| {
                signals.set(signals.get() + 1);
            },
        )
        .on_pointer_pan_zoom_update(move |_ctx, _update| zooms.set(zooms.get() + 1))
        .child(tap_counter(heard))
}

/// What a tester with no agent answers `sequence` with, and how many inputs of it
/// [`input_counter`] heard.
fn played_unobserved(sequence: &ActionSequence) -> (Result<(), ErrorObject>, u32) {
    let heard = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount_unobserved(input_counter(&heard), TestWindow::default());
    let answer = t.try_perform(sequence).map_err(|error| answer_of(&error));
    t.finish();
    (answer, heard.get())
}

/// A tester with no agent has no driver lease, so a gesture that ends holding a key is refused
/// with nothing of it played, and so are a trackpad gesture left begun and a scroll gesture a
/// wheel's phase left open; a key the window cannot deliver is refused as the agent refuses it.
/// Each refusal is the window's answer, with its code, its message and its retry advice, and
/// names no capability: the window takes the kind of input and refuses the sequence. The same
/// gesture ended in its sequence is played, and the view hears the inputs the refused one would
/// have reached it with.
///
/// Fails if a held key or a gesture under way is played with nothing left to end it, if a
/// refused gesture plays its tap, its scroll or its pinch, or if a refusal maps to another code,
/// message, retry or capability.
#[test]
fn an_unobserved_gesture_left_holding_a_key_is_refused() {
    use flui_protocol::error::Retry;
    use flui_protocol::input::{InputSource, ScrollPhase, TrackpadAction};

    let tap_and_key = |keys: Keys| {
        Gesture::new()
            .pointer(Pointer::touch(MIDDLE).down().up())
            .keys(keys)
            .build()
    };
    let unknown_key = Gesture::new()
        .keys(Keys::new().down("NoSuchKey").up("NoSuchKey"))
        .build();
    let pinch = |ends: bool| {
        let mut actions = vec![
            TrackpadAction::Begin { at: MIDDLE },
            TrackpadAction::Pinch { scale: 1.5 },
        ];
        if ends {
            actions.push(TrackpadAction::End);
        }
        ActionSequence::new(vec![InputSource::Trackpad {
            id: "pad".to_owned(),
            actions,
        }])
    };
    let scroll = |ends: bool| {
        let mut wheel = Wheel::at(MIDDLE)
            .precise()
            .in_phase(ScrollPhase::Began, 0.0, 0.0)
            .in_phase(ScrollPhase::Changed, 0.0, 12.0);
        if ends {
            wheel = wheel.in_phase(ScrollPhase::Ended, 0.0, 0.0);
        }
        Gesture::new().wheel(wheel).build()
    };
    let gesture_left = "the sequence ends holding 0 pointer(s), 1 scroll or trackpad gesture(s) \
                        under way and 0 key(s), and a host with no driver lease keeps \
                        nothing that lets them go";
    // Each refused sequence, its message, and the same gesture ended in its sequence with the
    // inputs the view hears of it.
    let cases = [
        (
            "a key left down",
            tap_and_key(Keys::new().down("a")),
            "the sequence ends holding 0 pointer(s), 0 scroll or trackpad gesture(s) under way \
             and 1 key(s), and a host with no driver lease \
             keeps nothing that lets them go",
            Some((tap_and_key(Keys::new().down("a").up("a")), 1)),
        ),
        (
            "a key the window does not know",
            unknown_key,
            "a key is a W3C key name (`Enter`) or the text it types (`a`)",
            None,
        ),
        (
            "a trackpad gesture left begun",
            pinch(false),
            gesture_left,
            Some((pinch(true), 1)),
        ),
        (
            "a wheel's scroll gesture left open",
            scroll(false),
            gesture_left,
            Some((scroll(true), 3)),
        ),
    ];
    for (case, sequence, message, ended) in cases {
        let (answer, heard) = played_unobserved(&sequence);
        let refused = answer.expect_err(case);
        assert_eq!(
            (
                refused.code,
                refused.message.as_str(),
                refused.retry,
                refused.capability.as_deref()
            ),
            (ErrorCode::InvalidArgument, message, Retry::Never, None),
            "{case}"
        );
        assert_eq!(heard, 0, "{case}: nothing of a refused gesture is played");
        if let Some((ended, inputs)) = ended {
            assert_eq!(
                played_unobserved(&ended),
                (Ok(()), inputs),
                "{case}: ended in its sequence, the gesture is played and heard"
            );
        }
    }
}

/// What a trackpad gesture did to the view of [`trackpad_target`]: how far the list scrolled,
/// and each cumulative scale and rotation its detector was told.
type TrackpadSeen = (f64, Vec<(f64, f64)>);

/// A list of 3000 px under a strip that reads a pinch: the upper half of the window scrolls
/// under `list`, and the lower half records each transform update into `zooms`.
fn trackpad_target(
    list: &ScrollController,
    zooms: &Rc<RefCell<Vec<(f64, f64)>>>,
) -> impl IntoView + use<> {
    let zooms = Rc::clone(zooms);
    Column::new((
        SizedBox::new(800.0, 300.0).child(
            SingleChildScrollView::new()
                .controller(list.clone())
                .child(SizedBox::new(800.0, 3000.0)),
        ),
        GestureDetector::new()
            .essential_gestures("the gesture is under test")
            .transform(TransformSlot::new().on_update(move |_ctx, details| {
                zooms.borrow_mut().push((details.scale, details.rotation));
            }))
            .behavior(HitTestBehavior::Opaque)
            .child(SizedBox::new(800.0, 300.0)),
    ))
}

/// A trackpad gesture of the builder is one source that ends where its steps end, each step the
/// action it names (a pinch or a pan split into equal steps, one step for none, a hold as a
/// pause), and it plays alike with the window's agent and without it: a pan over a list scrolls
/// it by the pan, as a wheel's delta would, and a pinch in two steps and a quarter turn reach a
/// detector as the cumulative scale and the clockwise rotation in radians.
///
/// Fails if the builder leaves the gesture begun, drops a part of a pan or a hold, or splits a
/// step it was told to play in one, if either depth refuses or drops a trackpad step, if a pinch
/// is reported as its last factor, or if the pan scrolls against its delta.
#[test]
fn a_trackpad_gesture_pans_and_zooms_alike_with_and_without_an_agent() {
    use flui_protocol::input::{InputSource, TrackpadAction};

    let over_list = LogicalPoint::new(400.0, 150.0);
    let over_strip = LogicalPoint::new(400.0, 450.0);
    let pan = || {
        Gesture::new()
            .trackpad(Trackpad::at(over_list).pan_in(0.0, 90.0, 3))
            .build()
    };
    let zoom = || {
        Gesture::new()
            .trackpad(Trackpad::at(over_strip).pinch_in(4.0, 2).rotate(90.0))
            .build()
    };
    assert_eq!(
        zoom().sources,
        [InputSource::Trackpad {
            id: "gesture-trackpad".to_owned(),
            actions: vec![
                TrackpadAction::Begin { at: over_strip },
                TrackpadAction::Pinch { scale: 2.0 },
                TrackpadAction::Pinch { scale: 2.0 },
                TrackpadAction::Rotate { degrees: 90.0 },
                TrackpadAction::End,
            ],
        }],
        "the gesture ends itself"
    );
    // What each builder step adds between the begin and the end.
    let steps = |pad: Trackpad| -> Vec<TrackpadAction> {
        let sources = Gesture::new().trackpad(pad).build().sources;
        let [InputSource::Trackpad { actions, .. }] = sources.as_slice() else {
            panic!("a trackpad gesture is one trackpad source: {sources:?}");
        };
        actions[1..actions.len() - 1].to_vec()
    };
    let pad = || Trackpad::at(over_list);
    let rows: [(&str, Trackpad, Vec<TrackpadAction>); 7] = [
        (
            "a pinch in one step is the whole factor",
            pad().pinch_in(4.0, 1),
            vec![TrackpadAction::Pinch { scale: 4.0 }],
        ),
        (
            "a pinch in no step is one step",
            pad().pinch_in(4.0, 0),
            vec![TrackpadAction::Pinch { scale: 4.0 }],
        ),
        (
            "a pan keeps both its parts",
            pad().pan(3.0, 5.0),
            vec![TrackpadAction::Pan { dx: 3.0, dy: 5.0 }],
        ),
        (
            "a pan in three steps is a third of each part a step",
            pad().pan_in(6.0, 90.0, 3),
            vec![TrackpadAction::Pan { dx: 2.0, dy: 30.0 }; 3],
        ),
        (
            "a pan in one step is the whole of it",
            pad().pan_in(6.0, 90.0, 1),
            vec![TrackpadAction::Pan { dx: 6.0, dy: 90.0 }],
        ),
        (
            "a pan in no step is one step",
            pad().pan_in(6.0, 90.0, 0),
            vec![TrackpadAction::Pan { dx: 6.0, dy: 90.0 }],
        ),
        (
            "a hold is a pause of its time between two steps",
            pad()
                .pan(0.0, 1.0)
                .hold(Duration::from_millis(40))
                .pan(0.0, 2.0),
            vec![
                TrackpadAction::Pan { dx: 0.0, dy: 1.0 },
                TrackpadAction::Pause { duration_ms: 40 },
                TrackpadAction::Pan { dx: 0.0, dy: 2.0 },
            ],
        ),
    ];
    for (case, built, expected) in rows {
        assert_eq!(steps(built), expected, "{case}");
    }

    let play = |observed: bool| -> TrackpadSeen {
        let list = ScrollController::new();
        let zooms = Rc::new(RefCell::new(Vec::new()));
        let view = trackpad_target(&list, &zooms);
        if observed {
            let mut t = Tester::mount(view);
            t.perform(&pan());
            t.perform(&zoom());
            t.finish();
        } else {
            let mut t = Tester::mount_unobserved(view, TestWindow::default());
            t.perform(&pan());
            t.perform(&zoom());
            t.finish();
        }
        let zooms = zooms.borrow().clone();
        (list.pixels(), zooms)
    };
    let quarter = std::f64::consts::FRAC_PI_2;
    let expected: TrackpadSeen = (90.0, vec![(2.0, 0.0), (4.0, 0.0), (4.0, quarter)]);
    assert_eq!(play(true), expected, "with the window's agent");
    assert_eq!(play(false), expected, "with no agent");
}

/// One pointer event as [`pointer_log`] keeps it: what happened, the pointer's kind, where, the
/// button of a press when it is not the primary one, and the event's time.
type Seen = (String, EventTime);

/// A window-sized target that records every pointer event it is delivered into `log`.
fn pointer_log(log: &Rc<RefCell<Vec<Seen>>>) -> impl IntoView + use<> {
    use flui_platform::input::pointer::{
        PointerButton, PointerEvent, PointerKind, PointerSample, PointerSource,
    };

    fn kind(pointer: &PointerSource) -> &'static str {
        match pointer.kind {
            PointerKind::Mouse => "mouse",
            PointerKind::Touch => "touch",
            PointerKind::Pen { .. } => "pen",
            _ => "other",
        }
    }
    fn at(sample: &PointerSample) -> String {
        let point = sample.position.get();
        format!("({}, {})", point.x, point.y)
    }
    let record = |log: &Rc<RefCell<Vec<Seen>>>| {
        let log = Rc::clone(log);
        move |_ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
            let seen = match dispatch.global {
                PointerEvent::Down(press) => {
                    let button = if press.button() == PointerButton::PRIMARY {
                        ""
                    } else {
                        " secondary"
                    };
                    (
                        format!(
                            "down {}{button} {}",
                            kind(&press.pointer),
                            at(&press.sample)
                        ),
                        press.sample.time,
                    )
                }
                PointerEvent::Up(release) => (
                    format!("up {} {}", kind(&release.pointer), at(&release.sample)),
                    release.sample.time,
                ),
                PointerEvent::Move(motion) => (
                    format!("move {} {}", kind(&motion.pointer), at(motion.current())),
                    motion.current().time,
                ),
                PointerEvent::Cancel(cancel) => {
                    (format!("cancel {}", kind(&cancel.pointer)), cancel.time)
                }
                other => (format!("{other:?}"), EventTime::from_nanos(0)),
            };
            log.borrow_mut().push(seen);
        }
    };
    Listener::new()
        .behavior(HitTestBehavior::Opaque)
        .on_pointer_down(record(log))
        .on_pointer_move(record(log))
        .on_pointer_up(record(log))
        .on_pointer_cancel(record(log))
        .child(SizedBox::new(800.0, 600.0))
}

/// A held pointer's verbs are each one step, and the window keeps what a step leaves: the press
/// is down between two steps, a move after it is a move of the pressed pointer, a sweep reports
/// its points a frame apart in one step, a flick lifts a frame after its last point, and a
/// cancel takes the pointer away with no release. A pointer is of its device, under the name its
/// constructor documents, and keeps its button, two pointers of two names are held at once, and
/// a path of another device is refused before anything is played. A press of a button already
/// down is a move with no second press, and a release of a button that is up sends nothing.
///
/// Fails if a verb lifts what it pressed, plays a sweep's points at one instant or a step each,
/// drops the button or the device, renames a device's pointer, shares one contact between two
/// names, or plays a path of a device the pointer is not.
#[test]
fn a_held_pointer_keeps_its_press_between_steps_and_reports_a_sweep_a_frame_apart() {
    use flui_protocol::input::{PointerButton, PointerDevice};

    let point = |x: f64, y: f64| LogicalPoint::new(x, y);
    let log = Rc::new(RefCell::new(Vec::<Seen>::new()));
    let mut t = Tester::mount(pointer_log(&log));
    let take = |log: &Rc<RefCell<Vec<Seen>>>| -> Vec<Seen> { log.borrow_mut().drain(..).collect() };
    let lines = |seen: &[Seen]| -> Vec<String> {
        seen.iter()
            .map(|(line, _)| line.clone())
            .collect::<Vec<String>>()
    };
    // The times between consecutive events of one step.
    let gaps = |seen: &[Seen]| -> Vec<Duration> {
        seen.windows(2)
            .map(|pair| Duration::from_nanos(pair[1].1.as_nanos() - pair[0].1.as_nanos()))
            .collect::<Vec<Duration>>()
    };

    for (built, name, device) in [
        (HeldPointer::touch(), "held-touch", PointerDevice::Touch),
        (HeldPointer::mouse(), "held-mouse", PointerDevice::Mouse),
        (HeldPointer::pen(), "held-pen", PointerDevice::Pen),
    ] {
        assert_eq!(
            built,
            HeldPointer::named(name, device),
            "a pointer of a device is the one of its documented name"
        );
    }

    let finger = HeldPointer::touch();
    finger.press(&mut t, point(100.0, 150.0));
    assert_eq!(lines(&take(&log)), ["down touch (100, 150)"], "a press");
    t.pump();
    assert_eq!(take(&log), [], "the press is held: nothing lifts it");
    finger.move_to(&mut t, point(100.0, 140.0));
    assert_eq!(lines(&take(&log)), ["move touch (100, 140)"], "one report");

    finger.sweep(
        &mut t,
        &[point(100.0, 120.0), point(100.0, 100.0), point(100.0, 80.0)],
    );
    let swept = take(&log);
    assert_eq!(
        lines(&swept),
        [
            "move touch (100, 120)",
            "move touch (100, 100)",
            "move touch (100, 80)"
        ]
    );
    assert_eq!(
        gaps(&swept),
        [FRAME, FRAME],
        "a sweep's points are a frame apart"
    );

    finger.flick(&mut t, &[point(100.0, 60.0), point(100.0, 40.0)]);
    let flicked = take(&log);
    assert_eq!(
        lines(&flicked),
        [
            "move touch (100, 60)",
            "move touch (100, 40)",
            "up touch (100, 40)"
        ]
    );
    assert_eq!(
        gaps(&flicked),
        [FRAME, FRAME],
        "the lift comes a frame after the last point"
    );

    let mouse = HeldPointer::mouse();
    mouse.press_button(&mut t, point(300.0, 200.0), PointerButton::Secondary);
    finger.press(&mut t, point(100.0, 150.0));
    mouse.release_button(&mut t, PointerButton::Secondary);
    finger.cancel(&mut t);
    assert_eq!(
        lines(&take(&log)),
        [
            "down mouse secondary (300, 200)",
            "down touch (100, 150)",
            "up mouse (300, 200)",
            "cancel touch"
        ],
        "two pointers of two names are held at once, each of its device"
    );

    mouse.press(&mut t, point(300.0, 200.0));
    take(&log);
    mouse.press(&mut t, point(310.0, 200.0));
    assert_eq!(
        lines(&take(&log)),
        ["move mouse (310, 200)"],
        "a press of a button already down is a move to its point and no second press"
    );
    mouse.release(&mut t);
    assert_eq!(lines(&take(&log)), ["up mouse (310, 200)"]);
    mouse.release(&mut t);
    assert_eq!(take(&log), [], "a button that is up lifts nothing");

    let pen = HeldPointer::pen();
    pen.play(
        &mut t,
        pen.path(point(400.0, 300.0))
            .down()
            .move_to(point(400.0, 280.0), FRAME),
    );
    pen.release(&mut t);
    assert_eq!(
        lines(&take(&log)),
        [
            "down pen (400, 300)",
            "move pen (400, 280)",
            "up pen (400, 280)"
        ],
        "a path is one step, and what it leaves pressed is held"
    );

    let refused = flui_foundation::panic::catch(|| {
        pen.play(&mut t, finger.path(point(10.0, 10.0)).down().up());
    })
    .expect_err("a pen plays no touch path");
    assert!(
        refused
            .text()
            .is_some_and(|text| text.contains("cannot play a Touch path")),
        "the refusal names both devices"
    );
    assert_eq!(take(&log), [], "nothing of a refused path is played");
    t.finish();
}

/// A wheel of the builder says what its device would, one scroll a tick at its point, and a
/// scrollable reads it on both depths: a precise scroll moves the content at once, by pixels,
/// and a notch of a wheel is eased to, so the content is part of the way there when the scroll
/// has been played and at its end once the frames settle.
///
/// Fails if the builder drops a scroll's unit, precision or phase or the pause between two,
/// if either depth loses the precision on the way to the scrollable, or if the two depths
/// disagree.
#[test]
fn a_wheel_names_its_precision_and_phase_and_scrolls_alike_with_and_without_an_agent() {
    use flui_protocol::input::{
        InputSource, ScrollPhase, ScrollPrecision, ScrollUnit, WheelAction,
    };

    let at = LogicalPoint::new(400.0, 150.0);
    let scroll = |delta_x, delta_y, unit, precision, phase| WheelAction::Scroll {
        at,
        delta_x,
        delta_y,
        unit,
        precision,
        phase,
    };
    assert_eq!(
        Gesture::new()
            .wheel(
                Wheel::at(at)
                    .scroll(1.0, 5.0)
                    .notched()
                    .lines(2.0, 3.0)
                    .hold(Duration::from_millis(40))
                    .precise()
                    .in_phase(ScrollPhase::Began, 0.0, 0.0)
                    .in_phase(ScrollPhase::Changed, 4.0, 24.0),
            )
            .build()
            .sources,
        [InputSource::Wheel {
            id: "gesture-wheel".to_owned(),
            actions: vec![
                scroll(1.0, 5.0, ScrollUnit::Pixel, ScrollPrecision::Unknown, None),
                scroll(2.0, 3.0, ScrollUnit::Line, ScrollPrecision::Notched, None),
                WheelAction::Pause { duration_ms: 40 },
                scroll(
                    0.0,
                    0.0,
                    ScrollUnit::Pixel,
                    ScrollPrecision::Precise,
                    Some(ScrollPhase::Began)
                ),
                scroll(
                    4.0,
                    24.0,
                    ScrollUnit::Pixel,
                    ScrollPrecision::Precise,
                    Some(ScrollPhase::Changed)
                ),
            ],
        }],
        "each scroll carries what the builder was told before it"
    );

    let precise = || {
        Gesture::new()
            .wheel(Wheel::at(at).precise().scroll(0.0, 60.0))
            .build()
    };
    let notch = || {
        Gesture::new()
            .wheel(Wheel::at(at).notched().scroll(0.0, 100.0))
            .build()
    };
    // The offset after the precise scroll, whether the notch was under way when it had been
    // played, and where the frames settle.
    let play = |observed: bool| -> (f64, bool, f64) {
        let list = ScrollController::new();
        let zooms = Rc::new(RefCell::new(Vec::new()));
        let view = trackpad_target(&list, &zooms);
        if observed {
            let mut t = Tester::mount(view);
            t.perform(&precise());
            let moved = list.pixels();
            t.perform(&notch());
            t.pump_for(FRAME * 2);
            let easing = list.pixels() > moved && list.pixels() < moved + 100.0;
            t.settle();
            t.finish();
            (moved, easing, list.pixels())
        } else {
            let mut t = Tester::mount_unobserved(view, TestWindow::default());
            t.perform(&precise());
            let moved = list.pixels();
            t.perform(&notch());
            t.pump_for(FRAME * 2);
            let easing = list.pixels() > moved && list.pixels() < moved + 100.0;
            t.settle();
            t.finish();
            (moved, easing, list.pixels())
        }
    };
    let expected = (60.0, true, 160.0);
    assert_eq!(play(true), expected, "with the window's agent");
    assert_eq!(play(false), expected, "with no agent");
}

/// A tester with no agent plays a gesture's hold as time on its clock: a press held past the
/// long-press delay is a long press, and one released before it is not.
///
/// Fails if the host plays the rows of a sequence at one instant, so that a hold takes no time.
#[test]
fn an_unobserved_gesture_held_past_the_long_press_delay_is_a_long_press() {
    let fired = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&fired);
    let mut t = Tester::mount_unobserved(
        Center::new().child(
            GestureDetector::new()
                .on_long_press(move |_ctx| counted.set(counted.get() + 1))
                .behavior(HitTestBehavior::Opaque)
                .child(SizedBox::new(40.0, 30.0)),
        ),
        TestWindow::default(),
    );
    let press = |hold| {
        Gesture::new()
            .pointer(Pointer::touch(MIDDLE).down().hold(hold).up())
            .build()
    };
    t.perform(&press(Duration::from_millis(300)));
    assert_eq!(
        fired.get(),
        0,
        "a press released at 300 ms is no long press"
    );
    t.perform(&press(Duration::from_millis(550)));
    assert_eq!(fired.get(), 1, "a press held for 550 ms is a long press");
    t.finish();
}

/// An empty box under a view of its own: two elements and one render object.
#[derive(Clone, StatelessView)]
struct WrappedBox;

impl StatelessView for WrappedBox {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::shrink()
    }
}

/// The elements and render objects of a column of `boxes` wrapped boxes, mounted with no agent:
/// what the frame counts of the whole window.
fn counts_of_wrapped_boxes(boxes: usize) -> (usize, usize) {
    let column = Column::new((0..boxes).map(|_| WrappedBox.boxed()).collect::<Vec<_>>());
    let mut t = Tester::mount_unobserved(column, TestWindow::default());
    let frame = t.frame();
    let counts = (frame.element_count(), frame.render_object_count());
    t.finish();
    counts
}

/// The frame counts every element and every render object of the window, the ones above the
/// mounted view included: two more wrapped boxes in one window spec add their four elements and
/// two render objects, and the count of three boxes holds more than the three boxes' own.
///
/// Fails if a count reads one tree for the other, or reads only the view's part of a tree.
#[test]
fn the_frame_counts_the_elements_and_render_objects_of_the_whole_window() {
    let (three, five) = (counts_of_wrapped_boxes(3), counts_of_wrapped_boxes(5));
    assert_eq!(
        (five.0 - three.0, five.1 - three.1),
        (4, 2),
        "two wrapped boxes add four elements and two render objects"
    );
    assert!(
        three.0 > 2 * 3 + 1 && three.1 > 3 + 1,
        "the root scopes and the presentation are counted: {three:?}"
    );
}

/// A tester with no agent picks one of several render objects of a type by a value read off
/// each, and aims a gesture at it: of three labels that each count their taps, a tap at the
/// centre of the one that reads "two" taps that one alone.
///
/// Fails if the read hands the function another object than the geometry beside it, if the
/// list leaves tree order, or if the geometry is not placed in the window.
#[test]
fn an_unobserved_tester_aims_at_the_render_object_a_read_picks() {
    let taps: [Rc<Cell<u32>>; 3] = std::array::from_fn(|_| Rc::new(Cell::new(0_u32)));
    let label = |text: &'static str, count: &Rc<Cell<u32>>| {
        let count = Rc::clone(count);
        GestureDetector::new()
            .on_tap(move |_ctx| count.set(count.get() + 1))
            .behavior(HitTestBehavior::Opaque)
            .child(SizedBox::new(120.0, 40.0).child(Text::new(text)))
    };
    let mut t = Tester::mount_unobserved(
        Center::new().child(Column::new((
            label("one", &taps[0]),
            label("two", &taps[1]),
            label("three", &taps[2]),
        ))),
        TestWindow::default(),
    );
    let read = t.frame().read_all::<RenderParagraph, String>(|paragraph| {
        paragraph
            .painter()
            .text()
            .map_or_default(flui_painting::typography::InlineSpan::to_plain_text)
            .to_string()
    });
    let texts: Vec<&str> = read.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        ["one", "two", "three"],
        "the paragraphs in tree order"
    );
    let (two, _) = read
        .iter()
        .find(|(_, text)| text == "two")
        .expect("a paragraph reads \"two\"");
    let centre = two
        .rect()
        .expect("a laid-out paragraph has bounds")
        .center();
    t.perform(&tap_at(LogicalPoint::new(centre.x, centre.y)));
    assert_eq!(
        taps.each_ref().map(|count| count.get()),
        [0, 1, 0],
        "the tap reached the label the read picked"
    );
    t.finish();
}

/// `draw_commands` lists the commands in paint order and places each in the window, across repaint
/// boundaries: a row of a boundary, a plain painter and a boundary reads left to right, each
/// swatch at its slot in the row.
///
/// Fails if the read walks the scene's layers in insertion order, where a boundary's content comes
/// after its parent's and sibling boundaries come reversed.
#[test]
fn draw_commands_follow_paint_order_across_repaint_boundaries() {
    use flui_widgets::RepaintBoundary;

    let swatch = |shade: u8| {
        CustomPaint::new()
            .size(Size::new(10.0, 10.0))
            .painter(Swatch(Color::rgb(shade, 0, 0)))
    };
    let mut t = Tester::mount(Center::new().child(group(
        "row",
        Row::new((
            RepaintBoundary::new().child(swatch(1)),
            swatch(2),
            RepaintBoundary::new().child(swatch(3)),
        )),
    )));
    let drawn = t
        .frame()
        .draw_commands(&find::id("row"))
        .expect("the group is a render object's");
    let painted: Vec<(Color, Matrix4)> = drawn
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Some((paint.color, command.transform)),
            _ => None,
        })
        .collect();
    // The row fills the window's width and centres its 10 px height.
    let top = (600.0 - 10.0) / 2.0;
    assert_eq!(
        painted,
        [(1, 0.0), (2, 10.0), (3, 20.0)].map(|(shade, left)| (
            Color::rgb(shade, 0, 0),
            Matrix4::translation(left, top, 0.0)
        ))
    );
    t.finish();
}

/// `draw_commands` reads a subtree larger than one inspection of the agent lists whole: six columns
/// of a thousand render objects, each ending in a swatch, give all six swatches in paint order.
#[test]
fn draw_commands_read_a_large_subtree_whole() {
    let column = |shade: u8| {
        let mut children: Vec<_> = (0..1000)
            .map(|_| SizedBox::new(1.0, 0.0).into_view().boxed())
            .collect();
        children.push(
            CustomPaint::new()
                .size(Size::new(1.0, 1.0))
                .painter(Swatch(Color::rgb(shade, 0, 0)))
                .into_view()
                .boxed(),
        );
        Column::new(children).into_view().boxed()
    };
    let columns: Vec<_> = (1..=6).map(column).collect();
    let mut t = Tester::mount(Center::new().child(group("many", Row::new(columns))));
    let drawn = t
        .frame()
        .draw_commands(&find::id("many"))
        .expect("the group is a render object's");
    let expected: Vec<Color> = (1..=6).map(|shade| Color::rgb(shade, 0, 0)).collect();
    assert_eq!(colors(&drawn), expected);
    t.finish();
}

/// A painter's region of its own semantics, with a stable identifier.
#[derive(Debug)]
struct RegionPainter;

impl CustomPainter for RegionPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        canvas.draw_rect(
            Rect::from_origin_size(Point::ZERO, size),
            &Paint::fill(Color::rgb(1, 0, 0)),
        );
    }
    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
    fn semantics_regions(&self, size: Size) -> Vec<flui_semantics::SemanticsRegion> {
        let mut config = flui_semantics::SemanticsConfiguration::new();
        config.set_label("dot");
        config.set_identifier("dot");
        vec![flui_semantics::SemanticsRegion::new(
            flui_semantics::SemanticsRegionKey(1),
            Rect::from_origin_size(Point::ZERO, size),
            config,
        )]
    }
}

/// `draw_commands` refuses a painter's authored region, which no render object forms: its drawing
/// is the painter's, located by the painter.
///
/// Fails if the read decodes the region's identity as a render object's.
#[test]
fn draw_commands_refuse_an_authored_region() {
    let mut t = Tester::mount(
        Center::new().child(
            CustomPaint::new()
                .size(Size::new(10.0, 10.0))
                .painter(RegionPainter),
        ),
    );
    let refused = t.frame().draw_commands(&find::id("dot"));
    assert!(
        matches!(refused, Err(TestError::NoRenderObject { .. })),
        "{refused:?}"
    );
    drop(refused);
    t.finish();
}

/// `Headless<UnobservedWindow>::perform` ends with an owner turn that drains work
/// queued by its frames, matching the observed path (ADR-0400 §2).
///
/// Red-check: omit the trailing owner turn in `Headless<UnobservedWindow>::perform`
/// (work queued by the gesture's post-frame callback stays undrained when
/// `perform` returns).
/// ```diff
/// src/scenario/headless.rs
///          host.play(actions)
///              .map_err(|refused| CallError::Failed(refused.into_error(window)))?;
/// -        host.owner_turn();
///          Ok(())
/// ```
#[test]
fn unobserved_perform_runs_an_owner_turn_to_drain_queued_work() {
    use std::cell::RefCell;

    use flui_platform::capability::{
        Activity, Capability, CapabilityRegistrar, CompletionSource, Plugin, ProviderContext,
        ResultCode, ResultKey, ResultTicket,
    };
    use flui_platform::{Unsupported, UnsupportedReason};
    use flui_scheduler::PostFrameHandle;
    use flui_testing::scenario::gesture::tap_at;
    use flui_testing::scenario::{ScriptedActivity, ScriptedAnswer, WindowSpec};
    use flui_widgets::GestureDetector;

    const PICK: ResultKey = match ResultKey::try_new("pick") {
        Ok(key) => key,
        Err(_) => panic!("BUG: a printable key"),
    };

    enum Picker {}
    #[derive(Clone)]
    struct PickerService {
        activity: Activity,
        completions: CompletionSource,
        heard: Rc<RefCell<Vec<ResultCode>>>,
    }
    impl Capability for Picker {
        type Handle = PickerService;
        const NAME: &'static str = "unobserved_perform_picker";
    }
    struct PickerPlugin;
    impl Plugin for PickerPlugin {
        fn register(&self, registrar: &mut CapabilityRegistrar) {
            registrar.provide::<Picker>(|ctx: &ProviderContext<'_>| {
                Ok(PickerService {
                    activity: ctx.activity().ok_or(Unsupported::of::<Picker>(
                        UnsupportedReason::NotOnThisPlatform,
                    ))?,
                    completions: ctx.completions().clone(),
                    heard: Rc::default(),
                })
            });
        }
    }

    type HeardResults = Rc<RefCell<Vec<ResultCode>>>;

    #[derive(Clone, StatefulView)]
    struct TapToAnswer {
        activity: ScriptedActivity,
        post_frame: Rc<RefCell<Option<PostFrameHandle>>>,
        heard: Rc<RefCell<Option<HeardResults>>>,
    }

    struct TapToAnswerState {
        _ticket: ResultTicket,
    }

    impl StatefulView for TapToAnswer {
        type State = TapToAnswerState;

        fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
            let service = ctx
                .capability::<Picker>()
                .expect("picker plugin registered");
            *self.heard.borrow_mut() = Some(Rc::clone(&service.heard));
            let request = service
                .activity
                .launch_for_result(&service.completions, PICK, |_| true)
                .expect("activity admitted");
            let (ticket, completion) = request.into_parts();
            let heard = Rc::clone(&service.heard);
            completion.on_complete(move |outcome| {
                if let Ok(Ok(answer)) = outcome {
                    heard.borrow_mut().push(answer.code());
                }
            });
            TapToAnswerState { _ticket: ticket }
        }
    }

    impl ViewState<TapToAnswer> for TapToAnswerState {
        fn build(&self, view: &TapToAnswer, _ctx: &dyn BuildContext) -> impl IntoView {
            let activity = view.activity.clone();
            let post_frame = Rc::clone(&view.post_frame);
            GestureDetector::new()
                .on_tap(move |_| {
                    let handle = post_frame
                        .borrow()
                        .clone()
                        .expect("post_frame captured after mount");
                    let activity = activity.clone();
                    handle
                        .schedule(move |_| {
                            activity.answer(0, ScriptedAnswer::with_intent(ResultCode::Ok));
                        })
                        .expect("live post-frame handle");
                })
                .child(ColoredBox::new(Color::RED))
        }
    }

    let activity = ScriptedActivity::new();
    let post_frame = Rc::new(RefCell::new(None));
    let heard = Rc::new(RefCell::new(None));
    let window = TestWindow::new(WindowSpec::new(100, 100))
        .plugin(PickerPlugin)
        .activity(&activity);
    let mut t = Tester::mount_unobserved(
        TapToAnswer {
            activity,
            post_frame: Rc::clone(&post_frame),
            heard: Rc::clone(&heard),
        },
        window,
    );
    *post_frame.borrow_mut() = Some(t.platform().post_frame_handle());

    t.perform(&tap_at(LogicalPoint::new(50.0, 50.0)));
    let results = heard
        .borrow()
        .as_ref()
        .expect("service mounted")
        .borrow()
        .clone();
    assert_eq!(
        results,
        [ResultCode::Ok],
        "UnobservedWindow::perform must end with an owner turn that drains queued completions"
    );
    t.finish();
}
