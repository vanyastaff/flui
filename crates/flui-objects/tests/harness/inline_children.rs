//! Rows of `RenderParagraph` with children in its text (ADR-0452 §5): where a child stands, what
//! it is measured under, which children the last layout shows, and what the paragraph predicts of
//! itself with them.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, TextDirection};
use flui_interaction::pointer::InteractionLane;
use flui_objects::RenderParagraph;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderSpan, TextAlign, TextOverflow, TextSpan, TextWrap,
};
use flui_painting::{DrawOp, TextLayoutError};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
    PaintContext,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{
    BoxQueryRun as _, FrameRun, Probe, RenderTester, TreeNode, box_node,
};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderResult};
use flui_semantics::{SemanticsConfiguration, SemanticsRole};

use super::paragraph_overflow::routes;
use super::records_a_clip;

/// The labels of the children a row mounts, in slot order.
pub(super) const CHILDREN: [&str; 3] = ["c0", "c1", "c2"];

/// What a frame asked of a [`Chip`].
#[derive(Debug, Default)]
pub(super) struct ChipCalls {
    pub(super) layouts: Cell<usize>,
    pub(super) baselines: Cell<usize>,
    pub(super) paints: Cell<usize>,
    /// The constraints of the last layout.
    pub(super) under: Cell<Option<BoxConstraints>>,
}

/// A box in a line of text: `size` where it may take it, and no narrower than `least` said of its
/// intrinsic width.
#[derive(Debug, Clone)]
pub(super) struct Chip {
    pub(super) size: Size,
    pub(super) least: f64,
    /// From its top to its baseline.
    pub(super) baseline: Option<f64>,
    /// It has no dry layout.
    pub(super) refuses_dry: bool,
    /// Its layout panics.
    pub(super) panics: Rc<Cell<bool>>,
    pub(super) chip_calls: Rc<ChipCalls>,
    pub(super) color: Color,
    pub(super) label: &'static str,
}

impl Chip {
    pub(super) fn new(width: f64, height: f64) -> Self {
        Self {
            size: Size::new(width, height),
            least: width,
            baseline: None,
            refuses_dry: false,
            panics: Rc::default(),
            chip_calls: Rc::default(),
            color: Color::RED,
            label: "chip",
        }
    }

    pub(super) fn with_baseline(mut self, baseline: f64) -> Self {
        self.baseline = Some(baseline);
        self
    }

    pub(super) fn chip_calls(&self) -> Rc<ChipCalls> {
        Rc::clone(&self.chip_calls)
    }
}

impl Inspect for Chip {
    fn kind(&self) -> &'static str {
        "Chip"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Chip {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        assert!(!self.panics.get(), "Chip: armed");
        self.chip_calls
            .layouts
            .set(self.chip_calls.layouts.get() + 1);
        self.chip_calls.under.set(Some(*ctx.constraints()));
        Ok(ctx.constraints().constrain(self.size))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        if self.refuses_dry {
            return Err(RenderError::contract_violation("Chip", "no dry layout"));
        }
        Ok(constraints.constrain(self.size))
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(self.baseline)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        self.chip_calls
            .baselines
            .set(self.chip_calls.baselines.get() + 1);
        Ok(self.baseline)
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.least)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size.width)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.chip_calls.paints.set(self.chip_calls.paints.get() + 1);
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(self.color));
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_label(self.label);
    }
}

/// At most `width` wide, and as high as a paragraph likes.
fn room(width: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, 1000.0)
}

/// A placeholder the child at its ordinal sizes.
fn child(alignment: PlaceholderAlignment) -> InlineSpan {
    PlaceholderSpan::measured(alignment).into()
}

/// The same on the baseline, for a row that does not read where a child stands across its line.
fn widget() -> InlineSpan {
    child(PlaceholderAlignment::Baseline)
}

fn words(text: &str) -> InlineSpan {
    TextSpan::new(text).into()
}

fn paragraph(parts: Vec<InlineSpan>) -> RenderParagraph {
    RenderParagraph::new(TextSpan::with_children(parts), TextDirection::Ltr)
}

/// `paragraph` over `chips`.
fn node(paragraph: RenderParagraph, chips: Vec<Chip>) -> TreeNode {
    chips.into_iter().zip(CHILDREN).fold(
        box_node(paragraph).label("text"),
        |paragraph, (chip, label)| paragraph.child(box_node(Chip { label, ..chip }).label(label)),
    )
}

/// The paragraph laid out and painted in a box at most `width` wide, with semantics.
fn shown(paragraph: RenderParagraph, chips: Vec<Chip>, width: f64) -> FrameRun {
    RenderTester::mount(node(paragraph, chips))
        .with_constraints(room(width))
        .with_semantics_enabled()
        .run_frame()
}

/// What `read` answers of the paragraph of `run`.
fn of_paragraph<R>(run: &impl Probe, read: impl FnOnce(&RenderParagraph) -> R) -> R {
    let id = run.id("text");
    read(
        run.pipeline()
            .render_object::<RenderParagraph>(id)
            .expect("the paragraph is mounted"),
    )
}

/// Where the child at `label` was put, and its size.
fn rect_of(run: &impl Probe, label: &str) -> Rect {
    let id = run.id(label);
    let at = run.offset(id);
    Rect::from_origin_size(at.to_point(), run.box_geometry(id))
}

/// The one box of the text in `range`.
fn box_of(run: &impl Probe, range: std::ops::Range<usize>) -> Rect {
    of_paragraph(run, |paragraph| {
        let boxes = paragraph
            .painter()
            .boxes_for_selection(range.start, range.end);
        let [only] = boxes.as_slice() else {
            panic!("{range:?} has one box, not {boxes:?}");
        };
        only.rect
    })
}

/// The box of the n-th placeholder's character of the text.
fn character(run: &impl Probe, placeholder: usize) -> Rect {
    let byte = of_paragraph(run, |paragraph| {
        let text = paragraph.painter().text().expect("the paragraph has text");
        text.placeholder_offsets()[placeholder].0
    });
    box_of(run, byte..byte + PlaceholderSpan::TEXT.len())
}

/// Whether two lengths are one, but for how an `f32` line rounds.
pub(super) fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

/// The labels of the nodes read under the paragraph's own, in reading order.
fn read(run: &FrameRun) -> Vec<String> {
    let owner = run.owner().semantics_owner().expect("semantics is on");
    let mut out = Vec::new();
    let mut pending = vec![owner.root().expect("the paragraph forms a node")];
    while let Some(id) = pending.pop() {
        let node = owner.get(id).expect("a node under a live one is live");
        out.extend(node.label().map(str::to_owned));
        pending.extend(node.children().iter().rev());
    }
    out
}

/// The rectangles a frame fills with `color`, where its children stand.
fn filled(run: &FrameRun, color: Color) -> usize {
    let list = run.draw_list();
    list.iter()
        .filter(|command| {
            matches!(&command.op, DrawOp::Rect { paint, .. }
                if paint.color == color)
        })
        .count()
}

/// Which children of the last frame are painted, hit at their middle and read.
fn seen(run: &FrameRun, colors: &[Color]) -> Vec<(bool, bool, bool)> {
    let read = read(run);
    colors
        .iter()
        .zip(CHILDREN)
        .map(|(&color, label)| {
            let middle = rect_of(run, label).center();
            (
                filled(run, color) > 0,
                run.hit(middle.x, middle.y).contains(&run.id(label)),
                read.iter().any(|read| read == label),
            )
        })
        .collect()
}

const SHOWN: (bool, bool, bool) = (true, true, true);
const ABSENT: (bool, bool, bool) = (false, false, false);

/// A child stands in its line between the words around it, and where the line has no room for it
/// it goes to the next one.
#[test]
fn harness_paragraph_places_an_inline_child_on_its_line() {
    let text = || paragraph(vec![words("Hello, "), widget(), words(" look")]);
    let run = shown(text(), vec![Chip::new(40.0, 10.0)], 1000.0);
    let chip = rect_of(&run, "c0");
    let (before, after) = (box_of(&run, 0..7), box_of(&run, 10..15));
    assert!(near(chip.left(), before.right()), "{chip:?} {before:?}");
    assert!(near(chip.right(), after.left()), "{chip:?} {after:?}");
    assert!(chip.top() >= before.top() && chip.bottom() <= before.bottom());

    let narrow = before.width() + 10.0;
    let run = shown(text(), vec![Chip::new(40.0, 10.0)], narrow);
    let wrapped = rect_of(&run, "c0");
    assert_eq!(wrapped.left(), 0.0, "it starts the second line");
    assert!(wrapped.top() >= before.bottom(), "{wrapped:?}");
}

/// A child on the baseline stands there with its own, one without a baseline with its bottom
/// edge, and only a child so aligned is asked for one.
#[test]
fn harness_paragraph_aligns_an_inline_child_to_the_baseline() {
    let cases = [
        (
            PlaceholderAlignment::Baseline,
            Chip::new(20.0, 30.0).with_baseline(12.0),
            Some(12.0),
        ),
        (
            PlaceholderAlignment::Baseline,
            Chip::new(20.0, 30.0),
            Some(30.0),
        ),
        (
            PlaceholderAlignment::Middle,
            Chip::new(20.0, 30.0).with_baseline(12.0),
            None,
        ),
    ];
    for (alignment, chip, on_the_baseline) in cases {
        let chip_calls = chip.chip_calls();
        let text = paragraph(vec![words("x"), child(alignment), words("y")]);
        let run = shown(text, vec![chip], 1000.0);
        let line = of_paragraph(&run, |paragraph| {
            paragraph.painter().line_metrics()[0].baseline
        });
        let top = rect_of(&run, "c0").top();
        match on_the_baseline {
            Some(distance) => {
                assert!(near(top + distance, line), "{alignment:?}: {top} on {line}");
                assert!(chip_calls.baselines.get() > 0, "{alignment:?}: read");
            }
            None => assert_eq!(chip_calls.baselines.get(), 0, "{alignment:?}: not read"),
        }
    }
}

/// One layout of the paragraph is one layout of each child, and a child that changes its size
/// moves the others and lays none of them out again.
#[test]
fn harness_paragraph_lays_each_inline_child_out_once() {
    let chips = vec![Chip::new(20.0, 10.0), Chip::new(30.0, 10.0)];
    let chip_calls: Vec<Rc<ChipCalls>> = chips.iter().map(Chip::chip_calls).collect();
    let layouts = || -> Vec<usize> {
        chip_calls
            .iter()
            .map(|chip_calls| chip_calls.layouts.get())
            .collect()
    };
    let text = paragraph(vec![words("a "), widget(), words(" b "), widget()]);
    let mut run = shown(text, chips, 1000.0);
    assert_eq!(layouts(), [1, 1]);

    let second = rect_of(&run, "c1");
    let first = run.id("c0");
    run.advance_layout::<Chip>(first, |chip| chip.size.width = 50.0);
    assert_eq!(layouts(), [2, 1]);
    let moved = rect_of(&run, "c1");
    assert!(near(moved.left(), second.left() + 30.0), "{moved:?}");

    let alignments = [
        (PlaceholderAlignment::Baseline, true),
        (PlaceholderAlignment::AboveBaseline, false),
        (PlaceholderAlignment::BelowBaseline, false),
        (PlaceholderAlignment::Top, false),
        (PlaceholderAlignment::Bottom, false),
        (PlaceholderAlignment::Middle, false),
    ];
    for (alignment, is_asked) in alignments {
        let chip = Chip::new(20.0, 10.0).with_baseline(8.0);
        let chip_calls = chip.chip_calls();
        shown(
            paragraph(vec![words("a "), child(alignment)]),
            vec![chip],
            1000.0,
        );
        assert_eq!(chip_calls.baselines.get() > 0, is_asked, "{alignment:?}");
    }
}

/// A child behind the ellipsis has no place: it is laid out, since its size decided what fits,
/// and neither painted, hit nor read; the one before it is.
#[test]
fn harness_paragraph_drops_a_truncated_inline_child_from_paint_hits_and_semantics() {
    let colors = [Color::RED, Color::BLUE];
    let chips = || {
        colors.map(|color| Chip {
            color,
            ..Chip::new(30.0, 10.0)
        })
    };
    let text = || {
        paragraph(vec![
            words("a "),
            widget(),
            words(" and the words after it "),
            widget(),
        ])
        .with_max_lines(Some(1))
        .with_overflow(TextOverflow::Ellipsis)
    };
    let run = shown(text(), chips().to_vec(), 1000.0);
    assert_eq!(seen(&run, &colors), [SHOWN, SHOWN], "premise: both fit");

    let chips = chips().to_vec();
    let chip_calls = chips[1].chip_calls();
    let run = shown(text(), chips, 120.0);
    assert_eq!(seen(&run, &colors), [SHOWN, ABSENT]);
    assert_eq!(chip_calls.layouts.get(), 1, "the hidden child is laid out");
}

/// The first child hidden, by an ellipsis at the start of the line, takes nothing from the one
/// after it.
#[test]
fn harness_paragraph_places_a_child_after_a_truncated_one() {
    let colors = [Color::RED, Color::BLUE];
    let chips = colors.map(|color| Chip {
        color,
        ..Chip::new(30.0, 10.0)
    });
    let text = paragraph(vec![
        widget(),
        words("the words before the end "),
        widget(),
        words(" z"),
    ])
    .with_wrap(TextWrap::NoWrap)
    .with_max_lines(Some(1))
    .with_overflow(TextOverflow::StartEllipsis);
    let run = shown(text, chips.to_vec(), 120.0);
    assert_eq!(seen(&run, &colors), [ABSENT, SHOWN]);
    let (chip, own) = (rect_of(&run, "c1"), character(&run, 1));
    assert!(near(chip.left(), own.left()) && chip.left() > 0.0);
}

/// A box the span sizes takes no child: the child of the measured one after it stands beside it.
#[test]
fn harness_paragraph_places_a_child_after_a_fixed_placeholder() {
    let fixed = PlaceholderSpan::fixed(25.0, 10.0, PlaceholderAlignment::Baseline);
    let text = paragraph(vec![fixed.into(), widget()]);
    let run = shown(text, vec![Chip::new(40.0, 10.0)], 1000.0);
    let chip = rect_of(&run, "c0");
    assert!(near(chip.left(), 25.0), "{chip:?}");
    assert_eq!(chip.width(), 40.0);
}

/// The left edges of the first `count` children.
fn lefts(run: &FrameRun, count: usize) -> Vec<f64> {
    CHILDREN[..count]
        .iter()
        .map(|label| rect_of(run, label).left())
        .collect()
}

/// In text read from right to left the first child is the rightmost.
#[test]
fn harness_paragraph_orders_inline_children_right_to_left_in_rtl() {
    let text = RenderParagraph::new(
        TextSpan::with_children(vec![words("שלום "), widget(), words(" עולם "), widget()]),
        TextDirection::Rtl,
    );
    let chips = vec![Chip::new(20.0, 10.0), Chip::new(20.0, 10.0)];
    let run = shown(text, chips, 1000.0);
    let lefts = lefts(&run, 2);
    assert!(lefts[0] > lefts[1], "{lefts:?}");
    for (slot, left) in lefts.into_iter().enumerate() {
        assert!(near(left, character(&run, slot).left()), "child {slot}");
    }
}

/// Children among Hebrew words of an English line stand in the order those words are read, each
/// at its own character.
#[test]
fn harness_paragraph_places_inline_children_in_mixed_direction_text() {
    let text = paragraph(vec![
        words("one "),
        widget(),
        words(" two שלום "),
        widget(),
        words(" עולם "),
        widget(),
        words(" טוב three"),
    ]);
    let chips = vec![Chip::new(20.0, 10.0); 3];
    let run = shown(text, chips, 1000.0);
    let lefts = lefts(&run, 3);
    assert!(
        lefts[0] < lefts[2] && lefts[2] < lefts[1],
        "the two among the Hebrew words are read from right to left: {lefts:?}"
    );
    for (slot, left) in lefts.into_iter().enumerate() {
        assert!(near(left, character(&run, slot).left()), "child {slot}");
    }
}

/// A justified line spreads its words, and a child moves with the words around it.
#[test]
fn harness_paragraph_moves_an_inline_child_with_justified_text() {
    let laid_out = |align| {
        let text = paragraph(vec![
            words("one two "),
            widget(),
            words(" three four five six seven eight"),
        ])
        .with_text_align(align);
        let run = RenderTester::mount(node(text, vec![Chip::new(20.0, 10.0)]))
            .with_constraints(BoxConstraints::new(155.0, 155.0, 0.0, 1000.0))
            .run_layout();
        (rect_of(&run, "c0"), character(&run, 0))
    };
    let (left, _) = laid_out(TextAlign::Left);
    let (justified, own) = laid_out(TextAlign::Justify);
    assert!(
        justified.left() > left.left() + 1.0,
        "{justified:?} {left:?}"
    );
    assert!(near(justified.left(), own.left()), "{justified:?} {own:?}");
}

/// The least and the most a paragraph takes hold its children's own, and its height at a width is
/// that of its lines around them, all of them.
#[test]
fn harness_paragraph_intrinsics_include_inline_children() {
    let chip = || Chip {
        least: 60.0,
        ..Chip::new(90.0, 40.0)
    };
    let text = || paragraph(vec![words("ab cd "), widget(), words(" ef")]);
    let mut run = shown(text(), vec![chip()], 1000.0);
    let id = run.id("text");
    let line = run.box_geometry(id);
    assert!(near(run.max_intrinsic_width(id, f64::INFINITY), line.width));
    assert_eq!(run.min_intrinsic_width(id, f64::INFINITY), 60.0);
    let own_words = shown(paragraph(vec![words("ab cd ")]), Vec::new(), 1000.0);
    let own_words = own_words.box_geometry(own_words.id("text"));
    assert!(own_words.width < 60.0, "premise: the child is the widest");

    for width in [1000.0, 95.0, 40.0] {
        let laid_out = shown(text(), vec![chip()], width);
        let height = laid_out.box_geometry(laid_out.id("text")).height;
        assert_eq!(run.max_intrinsic_height(id, width), height, "at {width}");
        assert_eq!(run.min_intrinsic_height(id, width), height, "at {width}");
    }
    let wrapped = run.max_intrinsic_height(id, 95.0);
    assert!(
        wrapped > line.height + own_words.height,
        "every line counts: {wrapped}"
    );
}

/// The size and the baseline a paragraph predicts are those of its layout around its children,
/// and a child that cannot be measured dry leaves the paragraph with no prediction.
#[test]
fn harness_paragraph_dry_layout_includes_inline_children() {
    let text = || paragraph(vec![words("ab cd "), widget(), words(" ef")]);
    let chip = || Chip::new(50.0, 40.0).with_baseline(9.0);
    for width in [1000.0, 60.0] {
        let mut run = shown(text(), vec![chip()], width);
        let id = run.id("text");
        let constraints = room(width);
        assert_eq!(run.dry_layout(id, constraints), run.box_geometry(id));
        let actual = of_paragraph(&run, |paragraph| {
            paragraph.painter().compute_distance_to_actual_baseline(
                flui_painting::typography::TextBaseline::Alphabetic,
            )
        });
        let dry = run
            .dry_baseline(id, constraints, TextBaseline::Alphabetic)
            .expect("a text has a baseline");
        assert!(near(dry, actual), "at {width}: {dry} for {actual}");
    }

    let refuses = Chip {
        refuses_dry: true,
        ..chip()
    };
    let mut run = shown(text(), vec![refuses], 1000.0);
    let id = run.id("text");
    let constraints = room(1000.0);
    let owner = run.owner_mut();
    assert!(matches!(
        owner.box_dry_layout(id, constraints),
        Err(RenderError::ContractViolation { .. })
    ));
    assert!(matches!(
        owner.box_dry_baseline(id, constraints, TextBaseline::Alphabetic),
        Err(RenderError::ContractViolation { .. })
    ));
}

/// A child may take the width the paragraph may, whether its lines break or not, and any height.
#[test]
fn harness_paragraph_bounds_a_child_by_its_own_width_when_it_does_not_wrap() {
    for wrap in [TextWrap::Wrap, TextWrap::NoWrap] {
        for (width, taken) in [(80.0, 80.0), (f64::INFINITY, 200.0)] {
            let chip = Chip::new(200.0, 10.0);
            let chip_calls = chip.chip_calls();
            let text = paragraph(vec![words("ab "), widget()]).with_wrap(wrap);
            let run = shown(text, vec![chip], width);
            assert_eq!(
                chip_calls.under.get(),
                Some(BoxConstraints::new(0.0, width, 0.0, f64::INFINITY)),
                "{wrap:?} in {width}"
            );
            assert_eq!(rect_of(&run, "c0").width(), taken, "{wrap:?} in {width}");
        }
    }
}

/// The error of a paragraph with one more placeholder than children or one more child than
/// placeholders, which says both numbers.
#[test]
fn harness_paragraph_refuses_children_that_differ_from_its_placeholders() {
    for (placeholders, children) in [(2, 1), (1, 2), (0, 1), (1, 0)] {
        let parts = std::iter::once(words("a "))
            .chain((0..placeholders).map(|_| widget()))
            .collect();
        let refused = RenderTester::mount(node(
            paragraph(parts),
            vec![Chip::new(20.0, 10.0); children],
        ))
        .with_constraints(room(100.0))
        .try_run_layout();
        assert!(
            matches!(
                refused,
                Err(RenderError::TextLayout(TextLayoutError::PlaceholderCount {
                    measured,
                    supplied,
                })) if (measured, supplied) == (placeholders, children)
            ),
            "{placeholders} placeholders, {children} children: {refused:?}"
        );
    }
}

/// A layout that fails, by its own error or a child's panic, leaves no child to hit or read, not
/// those of the layout before it, and the next one that succeeds shows them again.
#[test]
fn harness_paragraph_shows_no_child_after_a_failed_layout() {
    let colors = [Color::RED];
    let one = || TextSpan::with_children(vec![words("a "), widget()]);
    let set = |run: &mut FrameRun, text: TextSpan| {
        let id = run.id("text");
        flui_rendering::testing::update_render_object::<RenderParagraph>(
            run.owner_mut(),
            id,
            move |paragraph| paragraph.set_text(text),
        );
    };
    let shows = |run: &FrameRun| {
        let id = run.id("text");
        let size = run.box_geometry(id);
        of_paragraph(run, |paragraph| {
            paragraph.visits_child_for_semantics(0, size)
        })
    };
    let chip = Chip::new(20.0, 10.0);
    let panics = Rc::clone(&chip.panics);
    let mut run = shown(paragraph(vec![words("a "), widget()]), vec![chip], 1000.0);
    assert_eq!(seen(&run, &colors), [SHOWN], "premise");

    set(
        &mut run,
        TextSpan::with_children(vec![words("a "), widget(), widget()]),
    );
    assert!(run.try_pump().is_err());
    let middle = rect_of(&run, "c0").center();
    let chip = run.id("c0");
    assert!(!shows(&run) && !run.hit(middle.x, middle.y).contains(&chip));

    set(&mut run, one());
    run.pump();
    assert_eq!(seen(&run, &colors), [SHOWN], "a layout succeeded");

    panics.set(true);
    run.update::<Chip>(chip, |chip| chip.size.width = 30.0);
    let _: Result<_, RenderError> = run.try_pump();
    assert!(
        !shows(&run) && !run.hit(middle.x, middle.y).contains(&chip),
        "its size was a stand-in"
    );

    panics.set(false);
    run.update::<Chip>(chip, |chip| chip.size.width = 40.0);
    run.pump();
    assert_eq!(seen(&run, &colors), [SHOWN], "the child recovered");
    assert_eq!(rect_of(&run, "c0").width(), 40.0);
}

/// A paragraph that embeds no child is the painter's own layout, one label and no clip of its
/// children, with a box of a stated size in it too.
#[test]
fn harness_paragraph_without_inline_children_lays_out_as_before() {
    let fixed = PlaceholderSpan::fixed(25.0, 40.0, PlaceholderAlignment::Baseline);
    for (parts, label) in [
        (
            vec![words("some words on two lines")],
            "some words on two lines",
        ),
        (
            vec![words("a box "), fixed.into(), words("in text")],
            "a box in text",
        ),
    ] {
        let run = shown(paragraph(parts.clone()), Vec::new(), 90.0);
        let mut painter = flui_painting::TextPainter::new()
            .with_text(TextSpan::with_children(parts))
            .with_text_direction(TextDirection::Ltr);
        let mut context = flui_painting::TextContext::new(&flui_painting::FontCollection::new());
        painter
            .layout(&mut context, 0.0, 90.0)
            .expect("the text is laid out");
        assert_eq!(run.box_geometry(run.id("text")), painter.size());
        assert_eq!(read(&run), [label]);
        assert!(!records_a_clip(&run));
    }
}

/// A selected child is highlighted once, over what it paints, and the text around it behind its
/// glyphs. One an ellipsis hides is highlighted as the ellipsis is, behind.
#[test]
fn harness_paragraph_highlights_a_selected_inline_child_over_it() {
    const HIGHLIGHT: Color = Color::rgba(0, 0, 255, 64);
    let mut text = paragraph(vec![words("ab "), widget(), words(" cd")]);
    let _ = text.set_selection_color(HIGHLIGHT);
    let _ = text.set_selection(Some(1..8));
    let run = shown(text, vec![Chip::new(40.0, 10.0)], 1000.0);
    let chip = rect_of(&run, "c0");
    let list = run.draw_list();
    let drawn: Vec<(Color, Rect)> = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, paint } => Some((paint.color, *rect)),
            DrawOp::Paragraph { .. } => Some((Color::BLACK, Rect::ZERO)),
            _ => None,
        })
        .collect();
    let colors: Vec<Color> = drawn.iter().map(|&(color, _)| color).collect();
    assert_eq!(
        colors,
        [HIGHLIGHT, HIGHLIGHT, Color::BLACK, Color::RED, HIGHLIGHT],
        "both sides of the text, the glyphs, the child and its highlight"
    );
    let over = drawn[4].1;
    assert!(near(over.left(), chip.left()) && near(over.right(), chip.right()));
    assert!(
        over.top() <= chip.top() && over.bottom() >= chip.bottom(),
        "as high as its line: {over:?}"
    );
    for (_, behind) in &drawn[..2] {
        assert!(
            behind.right() <= over.left() + 0.01 || behind.left() >= over.right() - 0.01,
            "nothing is highlighted twice: {behind:?} {over:?}"
        );
    }

    let mut text = paragraph(vec![words("ab "), widget(), words(" cd")])
        .with_max_lines(Some(1))
        .with_overflow(TextOverflow::Ellipsis);
    let _ = text.set_selection_color(HIGHLIGHT);
    let _ = text.set_selection(Some(0..9));
    let run = shown(text, vec![Chip::new(40.0, 10.0)], 40.0);
    assert_eq!(seen(&run, &[Color::RED]), [ABSENT], "the ellipsis hides it");
    let list = run.draw_list();
    let colors: Vec<Color> = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Some(paint.color),
            DrawOp::Paragraph { .. } => Some(Color::BLACK),
            _ => None,
        })
        .collect();
    let (glyphs, behind) = colors.split_last().expect("the text is painted");
    assert_eq!(*glyphs, Color::BLACK, "nothing is over the glyphs");
    assert!(!behind.is_empty() && behind.iter().all(|&color| color == HIGHLIGHT));
}

/// The widgets in a link cut it, and it is one link to read where it has words in one part: the
/// parts with none are no links beside it. A link with no words at all is a link in each part.
#[test]
fn harness_paragraph_reads_a_link_by_its_words() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    /// Its name, what the link holds, and the name of each link node read.
    type Case = (&'static str, Vec<InlineSpan>, Vec<Option<&'static str>>);
    let cases: [Case; 4] = [
        (
            "words, two widgets",
            vec![words("Ada"), widget(), widget()],
            vec![Some("Ada")],
        ),
        (
            "a widget, words",
            vec![widget(), words("Ada")],
            vec![Some("Ada")],
        ),
        (
            "words on each side",
            vec![words("Ada "), widget(), words("Lovelace")],
            vec![Some("Ada "), Some("Lovelace")],
        ),
        ("a widget alone", vec![widget()], vec![None]),
    ];
    for (name, link, expected) in cases {
        let chips = link
            .iter()
            .filter(|part| matches!(part, InlineSpan::Placeholder(_)))
            .map(|_| Chip::new(20.0, 10.0))
            .collect();
        let text = paragraph(vec![
            words("ask "),
            TextSpan::with_children(link).with_link("app://ada").into(),
        ])
        .with_link_routes(routes(&lane, [7]));
        let run = shown(text, chips, 1000.0);
        let owner = run.owner().semantics_owner().expect("semantics is on");
        let links: Vec<Option<String>> = owner
            .tree()
            .iter()
            .filter(|(_, node)| node.config().role() == SemanticsRole::Link)
            .map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        let links: Vec<Option<&str>> = links.iter().map(Option::as_deref).collect();
        assert_eq!(links, expected, "{name}");
    }
}

/// Words of a link that are cut off name nothing, so the widget left of the link is the link; words
/// that show name it, and the widget beside them is none.
#[test]
fn harness_paragraph_reads_the_widget_of_a_link_whose_words_are_cut() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let text = |max_lines, overflow| {
        paragraph(vec![
            words("ask "),
            TextSpan::with_children(vec![widget(), words("Ada Lovelace")])
                .with_link("app://ada")
                .into(),
        ])
        .with_max_lines(max_lines)
        .with_overflow(overflow)
        .with_link_routes(routes(&lane, [7]))
    };
    let links = |run: &FrameRun| -> Vec<Option<String>> {
        let owner = run.owner().semantics_owner().expect("semantics is on");
        let nodes = owner.tree().iter().map(|(_, node)| node);
        nodes
            .filter(|node| node.config().role() == SemanticsRole::Link)
            .map(|node| {
                let focusable = node.config().is_focusable();
                assert!(focusable, "a link is reached by the keyboard");
                node.label().map(str::to_owned)
            })
            .collect()
    };
    let chip = || vec![Chip::new(20.0, 10.0)];
    let whole = shown(text(Some(1), TextOverflow::Clip), chip(), 1000.0);
    assert_eq!(links(&whole), [Some("Ada Lovelace".to_owned())]);

    let past = rect_of(&whole, "c0").right();
    for (name, max_lines, overflow, width) in [
        ("left out", Some(1), TextOverflow::Visible, past + 2.0),
        (
            "under an ellipsis",
            Some(1),
            TextOverflow::Ellipsis,
            past + 14.0,
        ),
    ] {
        let run = shown(text(max_lines, overflow), chip(), width);
        assert_eq!(
            seen(&run, &[Color::RED]),
            [SHOWN],
            "{name}: the widget shows"
        );
        assert_eq!(links(&run), [None], "{name}");
    }
}

/// A box that starts or stops clipping its text shows assistive technology other children, with
/// nothing laid out again.
#[test]
fn harness_paragraph_reads_its_children_by_the_box_that_clips_them() {
    let text = |overflow| paragraph(vec![words("some words "), widget()]).with_overflow(overflow);
    let mount = |overflow| {
        RenderTester::mount(node(text(overflow), vec![Chip::new(30.0, 10.0)]))
            .with_constraints(BoxConstraints::new(0.0, 90.0, 0.0, 16.0))
            .with_semantics_enabled()
            .run_frame()
    };
    let expected = [
        (TextOverflow::Visible, vec!["some words ", "c0"]),
        (TextOverflow::Clip, vec!["some words "]),
        (TextOverflow::Visible, vec!["some words ", "c0"]),
    ];
    let mut run = mount(TextOverflow::Visible);
    for (overflow, expected) in expected {
        let id = run.id("text");
        flui_rendering::testing::update_render_object::<RenderParagraph>(
            run.owner_mut(),
            id,
            |paragraph| paragraph.set_overflow(overflow),
        );
        run.pump();
        assert_eq!(read(&run), expected, "changed to {overflow:?}");
        assert_eq!(
            read(&mount(overflow)),
            expected,
            "mounted with {overflow:?}"
        );
    }
}

/// A selectable text whose words are all silenced publishes none of them, and its children are
/// read. One that is children alone silences nothing, and is published as the text it is.
#[test]
fn harness_paragraph_reads_the_children_of_a_silenced_text() {
    let silent = |text: &str| TextSpan::new(text).with_semantics_label("").into();
    let rows: [(&str, Vec<InlineSpan>, bool); 3] = [
        (
            "silenced",
            vec![silent("secret "), widget(), silent(" words")],
            false,
        ),
        (
            "words said",
            vec![silent("secret "), widget(), words(" words")],
            true,
        ),
        ("children alone", vec![widget()], true),
    ];
    for (name, parts, is_published) in rows {
        let mut text = paragraph(parts);
        let _ = text.set_selectable(Some(flui_semantics::SemanticsAnchor::new()));
        assert_eq!(text.is_document_text(), is_published, "{name}");
        let run = shown(text, vec![Chip::new(20.0, 10.0)], 1000.0);
        assert!(read(&run).iter().any(|label| label == "c0"), "{name}");
        assert!(
            !read(&run).iter().any(|label| label.contains("secret")),
            "{name}"
        );
        let owner = run.owner().semantics_owner().expect("semantics is on");
        let published: usize = owner
            .tree()
            .iter()
            .filter_map(|(_, node)| node.config().text_content())
            .map(flui_semantics::TextContent::run_count)
            .sum();
        assert_eq!(published > 0, is_published, "{name}");
    }
}

/// A routed link that says nothing is a link all the same, and the paragraph that publishes it is a
/// text with parts read by themselves, as one with words or a child is: also around a box of a
/// stated size, and where its words are silenced. Without a route there is nothing to read.
#[test]
fn harness_paragraph_reads_a_routed_link_that_says_nothing() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let link = |span: TextSpan| paragraph(vec![span.with_link("app://ada").into()]);
    let fixed = || -> InlineSpan {
        PlaceholderSpan::fixed(20.0, 10.0, PlaceholderAlignment::Baseline).into()
    };
    /// Its name, what the link holds, and whether its characters are a text to select.
    type Case = (&'static str, TextSpan, bool);
    let cases: [Case; 3] = [
        ("a child", TextSpan::with_children(vec![widget()]), true),
        (
            "a box of a stated size",
            TextSpan::with_children(vec![fixed()]),
            true,
        ),
        (
            "silenced words",
            TextSpan::new("logo").with_semantics_label(""),
            false,
        ),
    ];
    for (name, span, is_a_text) in cases {
        for selectable in [None, Some(flui_semantics::SemanticsAnchor::new())] {
            let mut text = link(span.clone()).with_link_routes(routes(&lane, [7]));
            let _ = text.set_selectable(selectable.clone());
            assert_eq!(text.is_document_text(), is_a_text, "{name}");
            let chips = (0..usize::from(name == "a child")).map(|_| Chip::new(20.0, 10.0));
            let run = shown(text, chips.collect(), 1000.0);
            let owner = run.owner().semantics_owner().expect("semantics is on");
            let root = owner.root().and_then(|root| owner.get(root));
            let root = root.expect("the paragraph forms a node");
            let own = root.config();
            let case = format!("{name}, selectable: {}", selectable.is_some());
            assert!(own.explicit_child_nodes(), "{case}");
            assert!(own.is_semantics_boundary(), "{case}");
            assert_eq!(own.text_direction(), Some(TextDirection::Ltr), "{case}");
            assert_eq!(own.anchors(), selectable.as_slice(), "{case}");
            let is_published = selectable.is_some() && is_a_text;
            assert_eq!(own.is_merge_boundary(), is_published, "{case}");
            assert_eq!(own.text_content().is_some(), is_published, "{case}");
            let links = root.children().iter().filter_map(|&child| owner.get(child));
            let links = links.filter(|node| node.config().role() == SemanticsRole::Link);
            assert_eq!(links.count(), 1, "{case}: the link is a node below it");
        }
    }

    let unrouted = link(TextSpan::with_children(vec![fixed()]));
    assert!(!unrouted.is_document_text());
    let run = shown(unrouted, Vec::new(), 1000.0);
    let owner = run.owner().semantics_owner().expect("semantics is on");
    let root = owner.root().and_then(|root| owner.get(root));
    let is_silent = |config: &SemanticsConfiguration| {
        !config.explicit_child_nodes() && config.text_direction().is_none()
    };
    assert!(root.is_none_or(|root| is_silent(root.config()) && root.children().is_empty()));
}
