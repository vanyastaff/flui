//! Paint sources a physical shape's live values read from (ADR-0423 §3): a
//! source of one value, and a source of a surface's three values behind one
//! notifier.

use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_objects::{RenderColoredBox, RenderDecoratedBox, RenderIcon, RenderParagraph};
use flui_painting::styling::{
    Border, BorderSide, BorderStyle, BoxDecoration, Color, FillAndBorder,
};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{DrawOp, PaintRecord, PaintSource, PaintValue, RecordField};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{FrameRun, RenderTester, TreeNode, box_node, update_render_object};
use flui_rendering::traits::RenderBox;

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

/// Mounts `text`, which paints in what a source holds, and holds that a
/// change of the source repaints it alone, that a detached one listens to
/// nothing, and that it takes the source `set_color` gives it while mounted.
fn follows_its_live_color<T: RenderBox<ParentData = BoxParentData> + Inspect>(
    text: T,
    set_color: fn(&mut T, Option<PaintValue<Color>>) -> RenderUpdateImpact,
) {
    let painted = |run: &FrameRun| run.draw_list().colors();
    let ink = one_value(Color::rgb(1, 2, 3));
    let mut text = text;
    let _: RenderUpdateImpact = set_color(&mut text, Some(live(&ink)));
    let mut run = RenderTester::mount(box_node(text))
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_frame();
    assert_eq!(painted(&run), [Color::rgb(1, 2, 3)]);
    assert_eq!(ink.listeners(), 1, "a mounted text listens to its colour");

    set(&ink, Color::rgb(4, 5, 6));
    assert_eq!(run.owner_mut().drain_pending_dirty(), 1);
    run.pump();
    assert_eq!(painted(&run), [Color::rgb(4, 5, 6)]);

    // Another source, and none, while it is mounted.
    let root = run.root();
    let other = one_value(Color::rgb(7, 8, 9));
    update_render_object::<T>(run.owner_mut(), root, |text| {
        set_color(text, Some(live(&other)))
    });
    assert_eq!([ink.listeners(), other.listeners()], [0, 1]);
    run.pump();
    assert_eq!(painted(&run), [Color::rgb(7, 8, 9)]);

    let detached = run
        .owner_mut()
        .detach_render_subtrees(&[root])
        .expect("the text detaches");
    assert_eq!(other.listeners(), 0, "a detached text listens to nothing");
    run.owner_mut()
        .attach_render_subtrees(detached)
        .expect("the text attaches again");
    assert_eq!(other.listeners(), 1);

    update_render_object::<T>(run.owner_mut(), root, |text| set_color(text, None));
    assert_eq!(other.listeners(), 0);
    run.pump();
    assert_eq!(
        painted(&run),
        [Color::BLACK],
        "without a colour it is black"
    );
}

/// Red-check: a detached text keeps listening to its colour.
/// ```diff
/// src/text/live_color.rs
/// -            live.subscription.detach(&mut failure);
/// +            let _ = live;
/// ```
pub(crate) fn harness_paragraph_follows_its_live_color() {
    let text = RenderParagraph::new(TextSpan::new("named"), TextDirection::Ltr);
    follows_its_live_color(text, RenderParagraph::set_live_color);
}

/// Red-check: an icon given a colour while it is mounted does not listen to it.
/// ```diff
/// src/text/live_color.rs
///          let replaced = std::mem::replace(&mut self.live, next);
///          let mut failure = FirstPanic::new();
/// -        self.follow(&mut failure);
/// ```
pub(crate) fn harness_icon_follows_its_live_color() {
    let icon = RenderIcon::new(24.0, Some('A'), TextStyle::new());
    follows_its_live_color(icon, |icon, color| icon.set_live_color(color, 1.0));
}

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
/// ```diff
/// /crates/flui-painting/src/paint_value.rs
/// -        Rc::ptr_eq(&self.source, &other.source) && std::ptr::fn_addr_eq(self.read, other.read)
/// +        std::ptr::fn_addr_eq(self.read, other.read)
/// ```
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
                &mut RenderDecoratedBox::new(BoxDecoration::with_color(Color::BLACK))
                    .with_fill_and_border(value),
            );
            impact
        });
        impact
    };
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
