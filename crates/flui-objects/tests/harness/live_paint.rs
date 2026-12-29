//! Paint sources a physical shape's live values read from (ADR-0423 §3): a
//! source of one value, and a source of a surface's three values behind one
//! notifier.

use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_objects::{RenderColoredBox, RenderDecoratedBox, RenderParagraph};
use flui_painting::styling::{
    Border, BorderSide, BorderStyle, BoxDecoration, Color, FillAndBorder,
};
use flui_painting::typography::TextSpan;
use flui_painting::{DrawOp, LiveValue, PaintRecord, PaintSource, PaintValue, RecordField};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, RenderTester, TreeNode, box_node, update_render_object};

use super::loose;

/// A source that paints one value.
pub(crate) type OneValue<T> = PaintSource<(T,)>;

/// A source painting `value` until it is written.
pub(crate) fn one_value<T: Copy + 'static>(value: T) -> Rc<OneValue<T>> {
    PaintRecord::source((value,), ())
}

/// What a test does to a source its owner writes.
pub(crate) trait Written<R> {
    /// Stores `record` and notifies when it changed; returns whether it did.
    fn write(&self, record: R) -> bool;

    /// The subscriptions its readers hold.
    fn listeners(&self) -> usize;
}

impl<R: Copy + PartialEq + 'static> Written<R> for PaintSource<R> {
    fn write(&self, record: R) -> bool {
        if self.replace_record(record) == record {
            return false;
        }
        self.notify();
        true
    }

    fn listeners(&self) -> usize {
        self.listener_count()
    }
}

/// Writes `value` into a source of one value; returns whether it changed.
pub(crate) fn set<T: Copy + PartialEq + 'static>(source: &OneValue<T>, value: T) -> bool {
    source.write((value,))
}

/// `source`'s value, read at paint.
pub(crate) fn live<T: Copy + PartialEq + 'static>(source: &Rc<OneValue<T>>) -> PaintValue<T> {
    PaintValue::live(Rc::clone(source), RecordField::<0>)
}

/// A surface's fill, shadow colour and elevation, written as one record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfacePaint {
    pub(crate) fill: Color,
    pub(crate) shadow: Color,
    pub(crate) elevation: f64,
}

/// A source of a surface's three values.
pub(crate) type SurfaceSource = PaintSource<(Color, Color, f64)>;

impl SurfacePaint {
    /// The record a [`SurfaceSource`] holds.
    pub(crate) fn record(self) -> (Color, Color, f64) {
        (self.fill, self.shadow, self.elevation)
    }
}

/// The fill of a [`SurfaceSource`].
pub(crate) const FILL: RecordField<0> = RecordField;

/// The shadow colour of a [`SurfaceSource`].
pub(crate) const SHADOW: RecordField<1> = RecordField;

/// The elevation of a [`SurfaceSource`].
pub(crate) const ELEVATION: RecordField<2> = RecordField;

/// A decorated box whose fill and border are read from `source`, over a child of 40 by 40.
fn live_box(source: &Rc<OneValue<FillAndBorder>>) -> TreeNode {
    box_node(Mounted::new(
        RenderDecoratedBox::new(BoxDecoration::with_color(Color::BLACK))
            .with_fill_and_border(live(source)),
    ))
    .child(box_node(RenderColoredBox::red(40.0, 40.0)))
}

/// `fill`, over which stands a border of `side` and one pixel.
fn bordered(fill: Color, side: Color) -> FillAndBorder {
    FillAndBorder {
        fill,
        border: Some(Border::all(BorderSide::new(side, 1.0, BorderStyle::Solid))),
    }
}

/// How often the box draws a rect of `fill` and a band of `side`.
fn drawn(run: &FrameRun, fill: Color, side: Color) -> (usize, usize) {
    let commands = run.draw_list();
    (
        commands.count(|op| matches!(op, DrawOp::Rect { paint, .. } if paint.color == fill)),
        commands.count(|op| matches!(op, DrawOp::DRRect { paint, .. } if paint.color == side)),
    )
}

/// A decorated box paints the fill and the border its source holds in place of its decoration's,
/// repaints at each change with one subscription, and lays nothing out for it.
///
/// Red-check: leave the live value out of the decoration that is painted, and the source is not
/// drawn.
/// ```diff
/// src/proxy/decorated_box.rs
/// -                .map(|live| live.source().get());
/// +                .and_then(|_| None);
/// ```
pub(super) fn harness_decorated_box_live_fill_and_border_repaint_without_layout() {
    let (white, grey) = (Color::WHITE, Color::rgb(90, 90, 90));
    let (blue, green) = (Color::rgb(0, 0, 255), Color::rgb(0, 255, 0));
    let source = one_value(bordered(white, grey));
    let mut run = RenderTester::mount(live_box(&source))
        .with_constraints(loose(200.0))
        .run_frame();
    assert_eq!(drawn(&run, white, grey), (1, 1));
    assert_eq!(drawn(&run, Color::BLACK, Color::BLACK), (0, 0));
    assert_eq!(source.listeners(), 1);

    let before = run.owner().counters();
    assert!(set(&source, bordered(blue, green)));
    run.pump();
    let after = run.owner().counters();
    assert_eq!(drawn(&run, blue, green), (1, 1));
    assert_eq!(drawn(&run, white, grey), (0, 0));
    assert_eq!(after.nodes_laid_out, before.nodes_laid_out);

    assert!(set(
        &source,
        FillAndBorder {
            fill: blue,
            border: None
        }
    ));
    run.pump();
    assert_eq!(drawn(&run, blue, green), (1, 0), "the border goes");
}

/// A box given another source follows that one alone, and one given the source it has keeps its
/// subscription; a fixed value ends it.
///
/// Red-check: compare two live values by anything but their source and field, and the box stays
/// with the first one.
pub(super) fn harness_decorated_box_swapped_live_value_follows_the_new_source() {
    let first = one_value(bordered(Color::WHITE, Color::BLACK));
    let blue = Color::rgb(0, 0, 255);
    let second = one_value(bordered(blue, Color::BLACK));
    let mut run = RenderTester::mount(live_box(&first))
        .with_constraints(loose(200.0))
        .run_frame();
    let root = run.root();
    let give = |run: &mut FrameRun, value: PaintValue<FillAndBorder>| {
        let mut impact = RenderUpdateImpact::NONE;
        update_render_object::<Mounted<RenderDecoratedBox>>(run.owner_mut(), root, |node| {
            impact = node.update(
                &mut RenderDecoratedBox::new(BoxDecoration::with_color(Color::WHITE))
                    .with_fill_and_border(value),
            );
            impact
        });
        impact
    };
    // The decoration given here is of another colour than the mounted one, which is not painted.
    assert!(give(&mut run, live(&first)).is_none(), "the same source");
    assert_eq!(first.listeners(), 1);
    assert_eq!(give(&mut run, live(&second)), RenderUpdateImpact::PAINT);
    assert_eq!([first.listeners(), second.listeners()], [0, 1]);
    run.pump();
    assert_eq!(drawn(&run, blue, Color::BLACK), (1, 1));

    let green = Color::rgb(0, 255, 0);
    let fixed = PaintValue::Fixed(bordered(green, Color::BLACK));
    assert_eq!(give(&mut run, fixed), RenderUpdateImpact::PAINT);
    assert_eq!(second.listeners(), 0);
    run.pump();
    assert_eq!(drawn(&run, green, Color::BLACK), (1, 1));
}

/// The colour the paragraph of `run` is drawn in.
fn text_color(run: &FrameRun) -> Option<Color> {
    run.draw_list()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { fill, .. } => fill.color(),
            _ => None,
        })
}

/// A paragraph whose root names no fill is drawn in the colour its source holds, repaints at each
/// change with one subscription, and lays nothing out for it. One mounted without a source is given
/// one later, and `None` ends the subscription.
///
/// Red-check: subscribe only what the paragraph has when it is mounted, and the source given later
/// is not listened to.
/// ```diff
/// src/text/paragraph.rs
/// -                live.attach(node.clone(), &mut failure);
/// +                let _ = node;
/// ```
pub(super) fn harness_paragraph_live_root_color_repaints_without_layout() {
    let (blue, green) = (Color::rgb(0, 0, 255), Color::rgb(0, 255, 0));
    let source = one_value(blue);
    let PaintValue::Live(color) = live(&source) else {
        panic!("a source's value is live")
    };
    let mut run = RenderTester::mount(box_node(RenderParagraph::new(
        TextSpan::new("label"),
        TextDirection::Ltr,
    )))
    .with_constraints(loose(200.0))
    .run_frame();
    let root = run.root();
    assert_eq!(text_color(&run), Some(Color::BLACK));

    let give = |run: &mut FrameRun, color: Option<LiveValue<Color>>| {
        let mut impact = RenderUpdateImpact::NONE;
        update_render_object::<RenderParagraph>(run.owner_mut(), root, |node| {
            impact = node.set_root_color(color);
            impact
        });
        run.pump();
        impact
    };
    let before = run.owner().counters();
    assert_eq!(
        give(&mut run, Some(color.clone())),
        RenderUpdateImpact::PAINT
    );
    assert_eq!(source.listeners(), 1);
    assert_eq!(text_color(&run), Some(blue));
    assert!(give(&mut run, Some(color)).is_none(), "the same source");
    assert_eq!(source.listeners(), 1);

    assert!(set(&source, green));
    run.pump();
    assert_eq!(text_color(&run), Some(green));
    assert_eq!(
        run.owner().counters().nodes_laid_out,
        before.nodes_laid_out,
        "a colour lays nothing out"
    );

    assert_eq!(give(&mut run, None), RenderUpdateImpact::PAINT);
    assert_eq!(source.listeners(), 0);
    assert_eq!(text_color(&run), Some(Color::BLACK));
}

/// A paragraph detached while it stays alive withdraws its subscription and keeps its source; one
/// given another while detached subscribes that one as it is attached back.
///
/// Red-check: leave the subscription in place at a detach, and the source keeps its listener.
/// ```diff
/// src/text/paragraph.rs
/// -        if let Some(live) = &mut self.root_color {
/// -            live.subscriptions.detach(&mut failure);
/// +        if let Some(live) = &mut self.root_color {
/// +            let _ = (live, &mut failure);
/// ```
pub(super) fn harness_paragraph_detached_live_root_color_marks_nothing() {
    let [first, second] = [Color::rgb(0, 0, 255), Color::rgb(0, 255, 0)].map(one_value);
    let color = |source| match live(source) {
        PaintValue::Live(color) => Some(color),
        PaintValue::Fixed(_) => None,
    };
    let mut paragraph = RenderParagraph::new(TextSpan::new("label"), TextDirection::Ltr);
    let _: RenderUpdateImpact = paragraph.set_root_color(color(&first));
    let mut run = RenderTester::mount(box_node(paragraph))
        .with_constraints(loose(200.0))
        .run_frame();
    let listeners = || [first.listeners(), second.listeners()];
    assert_eq!(listeners(), [1, 0]);

    let root = run.root();
    let detached = run
        .owner_mut()
        .detach_render_subtrees(&[root])
        .expect("the attached paragraph detaches");
    assert_eq!(listeners(), [0, 0]);
    update_render_object::<RenderParagraph>(run.owner_mut(), root, |node| {
        node.set_root_color(color(&second))
    });
    assert_eq!(listeners(), [0, 0], "a detached paragraph listens to none");
    run.owner_mut()
        .attach_render_subtrees(detached)
        .expect("the detached paragraph attaches again");
    assert_eq!(listeners(), [0, 1]);
}
