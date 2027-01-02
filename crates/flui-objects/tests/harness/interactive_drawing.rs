//! Rows of what a `RenderInteractive` draws beside its child (ADR-0593 §2): where it lies, what a
//! change of it marks, and what becomes of it when the painter panics.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{ChangeNotifier, Listenable};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::testing::inspect::tints_at;
use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, TrackTime};
use flui_objects::{
    FocusRingStyle, PaintOrder, RenderColoredBox, RenderInteractive, RenderListener,
    RenderRepaintBoundary, SurfaceOutline,
};
use flui_painting::DrawOp;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, box_node, update_render_object};
use flui_rendering::{RenderObject, RenderUpdateImpact as Impact};

const CHILD: Color = Color::RED;
const INK: Color = Color::BLUE;

/// Fills the box, in the colour of a track if it has one.
#[derive(Clone, Debug)]
struct Ink {
    color: Color,
    track: Option<ColorTrack>,
    source: Rc<ChangeNotifier>,
    /// What it answers when asked whether it draws something else.
    differs: bool,
    /// The question that panics.
    fails: Option<DrawingQuestion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawingQuestion {
    Comparison,
    Listenable,
    Settled,
}

impl Ink {
    fn new(color: Color) -> Self {
        Self {
            color,
            track: None,
            source: Rc::new(ChangeNotifier::new()),
            differs: true,
            fails: None,
        }
    }

    fn failing(self, drawing_question: DrawingQuestion) -> Self {
        Self {
            fails: Some(drawing_question),
            ..self
        }
    }

    fn asked(&self, what: DrawingQuestion) {
        assert!(self.fails != Some(what), "the painter fails: {what:?}");
    }
}

impl CustomPainter for Ink {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
        match &self.track {
            Some(track) => ctx.draw_in_moving_color(track, |canvas, color| {
                canvas.draw_rect(whole, &Paint::fill(color));
            }),
            None => ctx.canvas().draw_rect(whole, &Paint::fill(self.color)),
        }
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        self.asked(DrawingQuestion::Comparison);
        self.differs
    }

    fn should_rebuild_semantics(&self, _old: &dyn CustomPainter) -> bool {
        panic!("a control does not describe its drawing")
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        self.asked(DrawingQuestion::Listenable);
        Some(Rc::clone(&self.source) as Rc<dyn Listenable>)
    }

    fn motion_settled(&self, _at: TrackTime) {
        self.asked(DrawingQuestion::Settled);
    }
}

fn control(ink: Option<&Ink>, order: PaintOrder) -> RenderInteractive {
    RenderInteractive::new(RenderListener::new(HitTestBehavior::Opaque)).with_drawing(
        ink.map(|ink| Rc::new(ink.clone()) as Rc<dyn CustomPainter>),
        order,
    )
}

fn mount(control: RenderInteractive) -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(control))
                .label("control")
                .child(box_node(RenderColoredBox::red(40.0, 30.0))),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame()
}

/// Shows `next` in place of the control, and answers what that marks.
fn show(run: &mut FrameRun, mut next: RenderInteractive) -> Impact {
    let id = run.id("control");
    let impact = Cell::new(Impact::NONE);
    update_render_object::<Mounted<RenderInteractive>>(run.owner_mut(), id, |node| {
        impact.set(node.update(&mut next));
        impact.get()
    });
    impact.get()
}

/// The fills of the frame, in the order they are painted.
fn fills(run: &FrameRun) -> Vec<Color> {
    (run.draw_list().iter())
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Some(paint.color),
            _ => None,
        })
        .collect()
}

/// A control draws under its child or over it, and its focus ring over both; a drawing that moves
/// between the two paints again.
#[test]
fn harness_interactive_draws_under_its_child_or_over_it() {
    let ink = Ink {
        differs: false,
        ..Ink::new(INK)
    };
    let ring = (FocusRingStyle::BUILT_IN, SurfaceOutline::RECTANGLE);
    let ringed = |order| control(Some(&ink), order).with_focus_ring(Some(ring));

    let mut run = mount(ringed(PaintOrder::UnderChild));
    assert_eq!(fills(&run), [INK, CHILD]);
    assert_eq!(
        show(&mut run, ringed(PaintOrder::OverChild)),
        Impact::PAINT,
        "the painter is the same, and its place is not"
    );
    run.pump();
    assert_eq!(fills(&run), [CHILD, INK]);

    let commands = run.draw_list();
    let ink_at = (commands.iter())
        .position(|command| matches!(&command.op, DrawOp::Rect { paint, .. } if paint.color == INK))
        .expect("the ink");
    let over = commands.iter().skip(ink_at + 1);
    assert!(
        over.into_iter()
            .any(|command| matches!(command.op, DrawOp::DRRect { .. } | DrawOp::RRect { .. })),
        "the ring over the ink: {commands:?}"
    );

    let run = mount(control(None, PaintOrder::OverChild));
    assert_eq!(fills(&run), [CHILD]);
}

/// The painter's listenable paints the control while the painter is shown, and nothing after. A
/// painter that shows the same in place of another paints nothing, and is listened to.
#[test]
fn harness_interactive_listens_to_the_painter_it_shows() {
    let ink = Ink::new(INK);
    let mut run = mount(control(Some(&ink), PaintOrder::UnderChild));
    assert_eq!(ink.source.len(), 1);
    ink.source.notify_listeners();
    assert!(run.pump().painted);

    let alike = Ink {
        differs: false,
        ..Ink::new(INK)
    };
    let next = control(Some(&alike), PaintOrder::UnderChild);
    assert_eq!(show(&mut run, next), Impact::NONE);
    assert!(!run.pump().painted);
    assert_eq!((ink.source.len(), alike.source.len()), (0, 1));
    alike.source.notify_listeners();
    assert!(run.pump().painted);

    let other = Ink::new(Color::GREEN);
    let next = control(Some(&other), PaintOrder::UnderChild);
    assert_eq!(show(&mut run, next), Impact::PAINT);
    run.pump();
    assert_eq!(fills(&run), [Color::GREEN, CHILD]);

    let none = control(None, PaintOrder::UnderChild);
    assert_eq!(show(&mut run, none), Impact::PAINT);
    run.pump();
    assert_eq!((fills(&run), other.source.len()), (vec![CHILD], 0));

    let last = control(Some(&ink), PaintOrder::UnderChild);
    assert_eq!(show(&mut run, last), Impact::PAINT);
    assert_eq!(ink.source.len(), 1);
    // A node that leaves the tree and is kept is silent at once, not when it is dropped.
    let id = run.id("control");
    update_render_object::<Mounted<RenderInteractive>>(run.owner_mut(), id, |node| {
        RenderObject::<BoxProtocol>::detach(node);
        assert_eq!(ink.source.len(), 0);
        Impact::NONE
    });
}

/// A painter that panics as it is compared leaves the shown one. One that panics as it is listened
/// to is shown, and is listened to by the next update.
#[test]
fn harness_interactive_keeps_a_drawing_through_a_panic_of_its_painter() {
    let shown = Ink::new(INK);
    let mut run = mount(control(Some(&shown), PaintOrder::UnderChild));
    let fail = |run: &mut FrameRun, next: &Ink| {
        let next = control(Some(next), PaintOrder::UnderChild);
        let outcome = flui_foundation::panic::catch(|| show(run, next));
        assert!(outcome.is_err(), "the panic is the caller's");
    };

    let refused = Ink::new(Color::GREEN).failing(DrawingQuestion::Comparison);
    fail(&mut run, &refused);
    assert_eq!((shown.source.len(), refused.source.len()), (1, 0));
    shown.source.notify_listeners();
    assert!(run.pump().painted);
    assert_eq!(fills(&run), [INK, CHILD]);

    let deaf = Ink::new(Color::GREEN).failing(DrawingQuestion::Listenable);
    fail(&mut run, &deaf);
    assert_eq!((shown.source.len(), deaf.source.len()), (0, 0));
    assert!(run.pump().painted, "the mark outlives the unwind");
    assert_eq!(fills(&run), [Color::GREEN, CHILD]);

    let heard = Ink {
        fails: None,
        ..deaf
    };
    let next = control(Some(&heard), PaintOrder::UnderChild);
    let _ = show(&mut run, next);
    assert_eq!(heard.source.len(), 1);
}

/// A colour that moves by a track is stated until the track rests, then drawn as it rests, by a
/// painter in place of the one that was told too. The control paints it at rest though the painter
/// panics as it is told.
#[test]
fn harness_interactive_draws_a_track_until_it_rests() {
    let start = TrackTime::from_nanos(2_000_000_000);
    let whole = Duration::from_millis(100);
    let way = |from, to| {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
            .expect("a track")
            .into()
    };
    let dims = ColorTrack::new([way(1.0, 0.0), way(0.0, 0.0), way(0.0, 0.0), way(1.0, 1.0)]);
    let end = start.saturating_add(whole);
    let tints = |run: &FrameRun| tints_at(run.layer_tree().expect("a painted frame"), start).len();

    for fails in [None, Some(DrawingQuestion::Settled)] {
        let ink = Ink {
            track: Some(dims.clone()),
            fails,
            ..Ink::new(INK)
        };
        let mut run = mount(control(Some(&ink), PaintOrder::UnderChild));
        assert_eq!(tints(&run), 1);
        let told = flui_foundation::panic::catch(|| run.owner_mut().settle_tracks(end));
        assert_eq!(told.is_err(), fails.is_some());
        assert!(run.pump().painted);
        assert_eq!((tints(&run), fills(&run)), (0, vec![Color::BLACK, CHILD]));

        let next = control(Some(&ink), PaintOrder::UnderChild);
        assert_eq!(show(&mut run, next), Impact::PAINT);
        run.pump();
        assert_eq!(tints(&run), 0, "the report outlives the painter");
    }
}
