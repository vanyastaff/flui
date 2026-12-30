//! What each box with one child answers about its size before a layout (ADR-0521 §8): the least and
//! the most its content takes along each axis, and the size it takes under a set of limits.
//!
//! Each row was taken from the object as it was before its layout and its answers became one body,
//! so a row that moves is either a type the ADR lists, with the reason beside it, or a defect.
//! Five have moved: "a widest", the two "limited", "a container of a width" and "a container of a
//! widest" over words say at an open width how high the words are in the width the box lays them out
//! in, and said it of one line before.

use std::fmt::Write;
use std::rc::Rc;

use flui_animation::ConstantAnimation;
use flui_foundation::Leaf;
use flui_foundation::geometry::{Axis, EdgeInsets, Offset, RelativeRect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    AspectRatioFactor, CrossAxisAlignment, FractionFactor, LayoutConstraintsCell, OverflowBoxFit,
    RenderAlign, RenderAnimatedInset, RenderAnimatedSizeFactor, RenderAspectRatio, RenderBaseline,
    RenderColoredBox, RenderConstrainedBox, RenderConstrainedOverflowBox,
    RenderConstraintsTransformBox, RenderContainer, RenderFittedBox, RenderFlex,
    RenderFractionalTranslation, RenderFractionallySizedBox, RenderIntrinsicHeight,
    RenderIntrinsicWidth, RenderLayoutBuilder, RenderLimitedBox, RenderMask, RenderPadding,
    RenderRotatedBox, RenderSizedOverflowBox, TranslationFraction,
};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{RenderBox, TextBaseline};

const INF: f64 = f64::INFINITY;

/// Ten words in lines 10 high: 100 wide in one line, 20 wide at the least, and higher the narrower
/// it is. Its first line stands 8 below its top.
#[derive(Debug)]
struct Words;

impl Words {
    fn height_at(width: f64) -> f64 {
        10.0 * (100.0 / width.clamp(20.0, 100.0)).ceil()
    }

    fn size_in(constraints: BoxConstraints) -> Size {
        let width = constraints.constrain_width(100.0);
        constraints.constrain(Size::new(width, Self::height_at(width)))
    }
}

impl Inspect for Words {
    fn kind(&self) -> &'static str {
        "Words"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Words {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(Self::size_in(*ctx.constraints()))
    }

    fn compute_min_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(20.0)
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(100.0)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(Self::height_at(width))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(Self::height_at(width))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(Self::size_in(constraints))
    }

    fn compute_dry_baseline(
        &self,
        _: BoxConstraints,
        _: TextBaseline,
        _: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(Some(8.0))
    }

    fn compute_distance_to_actual_baseline(&self, _: TextBaseline) -> RenderResult<Option<f64>> {
        Ok(Some(8.0))
    }
}

/// The answers of `node`, alone and over a [`Words`], one line each.
fn answers(name: &str, node: impl Fn() -> TreeNode) -> String {
    let mut lines = String::new();
    for (over, tree) in [
        ("words", node().child(box_node(Words))),
        ("nothing", node()),
    ] {
        writeln!(lines, "{name} over {over}: {}", answers_of(tree))
            .expect("a string takes every line");
    }
    lines
}

/// The answers of the root of `tree`: its content sizes, then its size and its line within limits.
fn answers_of(tree: TreeNode) -> String {
    let mut run = RenderTester::mount(tree).run_mount();
    let root = run.root();
    let along: Vec<String> = [INF, 50.0]
        .into_iter()
        .map(|across| {
            format!(
                "w {} {} h {} {}",
                run.min_intrinsic_width(root, across),
                run.max_intrinsic_width(root, across),
                run.min_intrinsic_height(root, across),
                run.max_intrinsic_height(root, across),
            )
        })
        .collect();
    let within: Vec<String> = [
        BoxConstraints::UNCONSTRAINED,
        BoxConstraints::new(0.0, 50.0, 0.0, INF),
        BoxConstraints::new(0.0, 300.0, 0.0, 200.0),
        BoxConstraints::new(150.0, 150.0, 0.0, 200.0),
        BoxConstraints::new(60.0, 60.0, 60.0, 60.0),
    ]
    .into_iter()
    .map(|constraints| {
        let size = run.dry_layout(root, constraints);
        let line = run
            .dry_baseline(root, constraints, TextBaseline::Alphabetic)
            .map_or_else(|| "-".to_owned(), |line| line.to_string());
        format!("{}x{} {line}", size.width, size.height)
    })
    .collect();
    format!("{} | {}", along.join(" ; "), within.join(" ; "))
}

/// [`Words`] shown through a mask that would take 90 by 90 and has no line of text.
fn masked_words() -> TreeNode {
    box_node(Mounted::new(RenderMask))
        .child(box_node(Words))
        .child(box_node(RenderColoredBox::blue(90.0, 90.0)))
}

/// Before a layout a mask answers as its content alone does.
#[test]
fn a_mask_answers_about_its_size_as_its_content_does() {
    assert_eq!(answers_of(masked_words()), answers_of(box_node(Words)));
}

/// After a layout the line of a mask is its content's: a row that aligns by the lines moves it as far
/// down as it moves the content alone.
#[test]
fn a_mask_stands_on_the_line_of_its_content() {
    for (named, words) in [("alone", box_node(Words)), ("masked", masked_words())] {
        let lower = box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
            10.0, 0.0, 0.0, 0.0,
        ))));
        let run = RenderTester::mount(
            box_node(Mounted::new(
                RenderFlex::row().with_cross_axis_alignment(CrossAxisAlignment::Baseline),
            ))
            .child(lower.child(box_node(Words)).label("lower"))
            .child(words.label("words")),
        )
        .with_constraints(BoxConstraints::loose(Size::new(400.0, 200.0)))
        .run_frame();
        assert_eq!(run.offset(run.id("lower")), Offset::ZERO, "{named}");
        assert_eq!(
            run.offset(run.id("words")),
            Offset::new(100.0, 10.0),
            "{named}"
        );
    }
}

/// A content without a line has none in a mask either, whatever the mask has.
#[test]
fn a_mask_takes_no_line_from_the_child_that_only_masks() {
    let masked = {
        box_node(Mounted::new(RenderMask))
            .child(box_node(RenderColoredBox::blue(90.0, 90.0)))
            .child(box_node(Words))
            .label("masked")
    };
    let mut run = RenderTester::mount(masked)
        .with_constraints(BoxConstraints::loose(Size::new(400.0, 200.0)))
        .run_frame();
    let root = run.root();
    assert_eq!(run.baseline(root, TextBaseline::Alphabetic), None);
    let room = BoxConstraints::loose(Size::new(400.0, 200.0));
    assert_eq!(run.dry_baseline(root, room, TextBaseline::Alphabetic), None);
}

/// A container with a margin and a padding.
fn contained(alignment: Option<Alignment>, limits: Option<BoxConstraints>) -> TreeNode {
    box_node(Mounted::new(
        RenderContainer::new()
            .with_margin(EdgeInsets::new(1.0, 2.0, 3.0, 4.0))
            .with_padding(EdgeInsets::new(5.0, 6.0, 7.0, 8.0))
            .with_alignment(alignment)
            .with_additional_constraints(limits),
    ))
}

#[test]
fn the_content_sizes_of_a_family_are_pinned() {
    let half = FractionFactor::HALF;
    let square = AspectRatioFactor::SQUARE;
    let wide = AspectRatioFactor::new_unchecked(2.0);
    let limits = |least_w, most_w, least_h, most_h| {
        Mounted::new(RenderConstrainedBox::new(BoxConstraints::new(
            least_w, most_w, least_h, most_h,
        )))
    };
    let answers = [
        answers("padding", || {
            box_node(Mounted::new(RenderPadding::new(EdgeInsets::new(
                1.0, 2.0, 3.0, 4.0,
            ))))
        }),
        answers("align", || {
            box_node(Mounted::new(RenderAlign::new(Alignment::BOTTOM_RIGHT)))
        }),
        answers("align with factors", || {
            box_node(Mounted::new(
                RenderAlign::new(Alignment::CENTER)
                    .with_width_factor(2.0)
                    .with_height_factor(0.5),
            ))
        }),
        answers("no limits", || box_node(limits(0.0, INF, 0.0, INF))),
        answers("tight limits", || box_node(limits(70.0, 70.0, 30.0, 30.0))),
        answers("a widest", || box_node(limits(0.0, 40.0, 0.0, INF))),
        answers("a narrowest", || box_node(limits(120.0, INF, 25.0, INF))),
        answers("expanded limits", || box_node(limits(INF, INF, 0.0, INF))),
        answers("limited", || {
            box_node(Mounted::new(RenderLimitedBox::new(Some(40.0), Some(15.0))))
        }),
        answers("limited in width", || {
            box_node(Mounted::new(RenderLimitedBox::new(Some(40.0), None)))
        }),
        answers("a square", || {
            box_node(Mounted::new(RenderAspectRatio::new(square)))
        }),
        answers("twice as wide as high", || {
            box_node(Mounted::new(RenderAspectRatio::new(wide)))
        }),
        answers("half the width", || {
            box_node(Mounted::new(
                RenderFractionallySizedBox::new().with_width_factor(half),
            ))
        }),
        answers("half of both", || {
            box_node(Mounted::new(
                RenderFractionallySizedBox::new()
                    .with_width_factor(half)
                    .with_height_factor(half)
                    .with_alignment(Alignment::TOP_LEFT),
            ))
        }),
        answers("none of the height", || {
            box_node(Mounted::new(
                RenderFractionallySizedBox::new().with_height_factor(FractionFactor::ZERO),
            ))
        }),
        answers("its width", || {
            box_node(Mounted::new(RenderIntrinsicWidth::unconstrained()))
        }),
        answers("its width in steps", || {
            box_node(Mounted::new(RenderIntrinsicWidth::new(
                Some(30.0),
                Some(7.0),
            )))
        }),
        answers("its height", || {
            box_node(Mounted::new(RenderIntrinsicHeight::new()))
        }),
        answers("a line at 30", || {
            box_node(Mounted::new(RenderBaseline::new(
                TextBaseline::Alphabetic,
                30.0,
            )))
        }),
        answers("overflow of 80 at the most", || {
            box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                Alignment::CENTER,
                None,
                Some(80.0),
                None,
                None,
                OverflowBoxFit::DeferToChild,
            )))
        }),
        answers("overflow of 40 that fills", || {
            box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                Alignment::CENTER,
                Some(40.0),
                Some(40.0),
                None,
                None,
                OverflowBoxFit::Max,
            )))
        }),
        answers("overflow from 120", || {
            box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                Alignment::CENTER,
                Some(120.0),
                None,
                None,
                None,
                OverflowBoxFit::DeferToChild,
            )))
        }),
        answers("a size of 70 by 30", || {
            box_node(Mounted::new(RenderSizedOverflowBox::centered(70.0, 30.0)))
        }),
        answers("free along both", || {
            box_node(Mounted::new(RenderConstraintsTransformBox::new(
                Alignment::CENTER,
                None,
                Clip::None,
            )))
        }),
        answers("free in height", || {
            box_node(Mounted::new(RenderConstraintsTransformBox::new(
                Alignment::CENTER,
                Some(Axis::Horizontal),
                Clip::None,
            )))
        }),
        answers("turned by a quarter", || {
            box_node(Mounted::new(RenderRotatedBox::new(1)))
        }),
        answers("turned by a half", || {
            box_node(Mounted::new(RenderRotatedBox::new(2)))
        }),
        answers("fitted", || {
            box_node(Mounted::new(RenderFittedBox::default()))
        }),
        answers("scaled down", || {
            box_node(Mounted::new(
                RenderFittedBox::default().with_fit(BoxFit::ScaleDown),
            ))
        }),
        answers("moved by a half", || {
            box_node(Mounted::new(RenderFractionalTranslation::translated(
                TranslationFraction::new(0.5, 0.5),
            )))
        }),
        answers("inset by an animation", || {
            let rect = RelativeRect::from_ltrb(-10.0, 3.0, 30.0, 4.0);
            box_node(Mounted::new(RenderAnimatedInset::new(
                Rc::new(ConstantAnimation::new(rect)),
                Clip::None,
            )))
        }),
        answers("half of the height by an animation", || {
            box_node(Mounted::new(RenderAnimatedSizeFactor::new(
                Axis::Vertical,
                Rc::new(ConstantAnimation::new(0.5)),
                Alignment::TOP_LEFT,
            )))
        }),
        answers("a container", || contained(None, None)),
        answers("a container that aligns", || {
            contained(Some(Alignment::BOTTOM_RIGHT), None)
        }),
        answers("a container of a width", || {
            contained(None, Some(BoxConstraints::new(70.0, 70.0, 0.0, INF)))
        }),
        answers("a container of a height that aligns", || {
            let high = BoxConstraints::new(0.0, INF, 45.0, 45.0);
            contained(Some(Alignment::CENTER), Some(high))
        }),
        answers("a container of a size", || {
            contained(None, Some(BoxConstraints::tight(Size::new(70.0, 45.0))))
        }),
        answers("a container of a widest", || {
            contained(None, Some(BoxConstraints::new(30.0, 60.0, 0.0, INF)))
        }),
    ]
    .concat();
    assert_eq!(answers, ANSWERS, "the answers now:\n{answers}");
}

/// A container whose own limits leave one width answers with it over a child that says nothing of
/// its size before a layout.
#[test]
fn a_container_of_one_width_answers_over_a_child_that_does_not() {
    let limits = BoxConstraints::new(70.0, 70.0, 0.0, INF);
    let builder = RenderLayoutBuilder::new(Rc::new(LayoutConstraintsCell::new()));
    let mut run =
        RenderTester::mount(contained(None, Some(limits)).child(box_node(builder))).run_mount();
    let root = run.root();
    for across in [INF, 50.0] {
        assert_eq!(run.min_intrinsic_width(root, across), 76.0);
        assert_eq!(run.max_intrinsic_width(root, across), 76.0);
    }
}

/// A child whose one side follows the other is asked within the limits it is laid out in: these
/// answered with the size of what it holds before.
#[test]
fn a_child_of_one_ratio_is_asked_within_the_limits_it_has() {
    let wide = || {
        box_node(Mounted::new(RenderAspectRatio::new(
            AspectRatioFactor::new_unchecked(2.0),
        )))
        .child(box_node(Words))
    };
    let limits = BoxConstraints::new(0.0, INF, 0.0, 30.0);
    for (name, node, expected) in [
        (
            "limited",
            box_node(Mounted::new(RenderLimitedBox::height(30.0))),
            60.0,
        ),
        (
            "within limits",
            box_node(Mounted::new(RenderConstrainedBox::new(limits))),
            60.0,
        ),
    ] {
        let mut run = RenderTester::mount(node.child(wide())).run_mount();
        let root = run.root();
        assert_eq!(run.max_intrinsic_width(root, INF), expected, "{name}");
        let size = run.dry_layout(root, BoxConstraints::UNCONSTRAINED);
        assert_eq!(size.width, expected, "{name}: as it is laid out");
    }

    let steps = RenderIntrinsicWidth::new(Some(30.0), Some(7.0));
    let mut run = RenderTester::mount(box_node(Mounted::new(steps)).child(wide())).run_mount();
    let root = run.root();
    let size = run.dry_layout(root, BoxConstraints::UNCONSTRAINED);
    assert_eq!(size, Size::new(120.0, 14.0));
    assert_eq!(run.max_intrinsic_height(root, INF), size.height);
}

const ANSWERS: &str = "\
padding over words: w 26 106 h 14 14 ; w 26 106 h 34 34 | 106x14 9 ; 50x34 9 ; 106x14 9 ; 150x14 9 ; 60x60 9
padding over nothing: w 6 6 h 4 4 ; w 6 6 h 4 4 | 6x4 - ; 6x4 - ; 6x4 - ; 150x4 - ; 60x60 -
align over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 300x200 198 ; 150x200 198 ; 60x60 48
align over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 50x0 - ; 300x200 - ; 150x200 - ; 60x60 -
align with factors over words: w 40 200 h 5 5 ; w 40 200 h 10 10 | 200x5 5.5 ; 50x10 3 ; 200x5 5.5 ; 150x5 5.5 ; 60x60 28
align with factors over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
no limits over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
no limits over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
tight limits over words: w 70 70 h 30 30 ; w 70 70 h 30 30 | 70x30 8 ; 50x30 8 ; 70x30 8 ; 150x30 8 ; 60x60 8
tight limits over nothing: w 70 70 h 30 30 ; w 70 70 h 30 30 | 70x30 - ; 50x30 - ; 70x30 - ; 150x30 - ; 60x60 -
a widest over words: w 20 40 h 30 30 ; w 20 40 h 20 20 | 40x30 8 ; 40x30 8 ; 40x30 8 ; 150x10 8 ; 60x60 8
a widest over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
a narrowest over words: w 120 120 h 25 25 ; w 120 120 h 25 25 | 120x25 8 ; 50x25 8 ; 120x25 8 ; 150x25 8 ; 60x60 8
a narrowest over nothing: w 120 120 h 25 25 ; w 120 120 h 25 25 | 120x25 - ; 50x25 - ; 120x25 - ; 150x25 - ; 60x60 -
expanded limits over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | infx10 8 ; 50x20 8 ; 300x10 8 ; 150x10 8 ; 60x60 8
expanded limits over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | infx0 - ; 50x0 - ; 300x0 - ; 150x0 - ; 60x60 -
limited over words: w 20 100 h 30 30 ; w 20 100 h 20 20 | 40x15 8 ; 50x15 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
limited over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
limited in width over words: w 20 100 h 30 30 ; w 20 100 h 20 20 | 40x30 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
limited in width over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
a square over words: w 20 100 h 10 10 ; w 50 50 h 50 50 | 0x0 8 ; 50x50 8 ; 200x200 8 ; 150x150 8 ; 60x60 8
a square over nothing: w 0 0 h 0 0 ; w 50 50 h 50 50 | 0x0 - ; 50x50 - ; 200x200 - ; 150x150 - ; 60x60 -
twice as wide as high over words: w 20 100 h 10 10 ; w 100 100 h 25 25 | 0x0 8 ; 50x25 8 ; 300x150 8 ; 150x75 8 ; 60x60 8
twice as wide as high over nothing: w 0 0 h 0 0 ; w 100 100 h 25 25 | 0x0 - ; 50x25 - ; 300x150 - ; 150x75 - ; 60x60 -
half the width over words: w 40 200 h 10 10 ; w 40 200 h 40 40 | 0x50 8 ; 25x40 8 ; 150x10 8 ; 150x20 8 ; 60x60 8
half the width over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 25x0 - ; 150x0 - ; 150x0 - ; 60x60 -
half of both over words: w 40 200 h 20 20 ; w 40 200 h 80 80 | 0x0 8 ; 25x0 8 ; 150x100 8 ; 150x100 8 ; 60x60 8
half of both over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 25x0 - ; 150x100 - ; 150x100 - ; 60x60 -
none of the height over words: w 20 100 h 0 0 ; w 20 100 h 0 0 | 100x0 8 ; 50x0 8 ; 100x0 8 ; 150x0 8 ; 60x60 38
none of the height over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
its width over words: w 100 100 h 10 10 ; w 100 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
its width over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
its width in steps over words: w 120 120 h 14 14 ; w 120 120 h 21 21 | 120x14 8 ; 50x21 8 ; 120x14 8 ; 150x14 8 ; 60x60 8
its width in steps over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
its height over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
its height over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
a line at 30 over words: w 20 100 h 32 32 ; w 20 100 h 42 42 | 100x32 30 ; 50x42 30 ; 100x32 30 ; 150x32 30 ; 60x60 30
a line at 30 over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
overflow of 80 at the most over words: w 20 80 h 20 20 ; w 20 80 h 20 20 | 80x20 8 ; 50x20 8 ; 80x20 8 ; 150x20 8 ; 60x60 8
overflow of 80 at the most over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
overflow of 40 that fills over words: w 40 40 h 30 30 ; w 40 40 h 30 30 | 40x30 8 ; 50x30 8 ; 300x200 93 ; 150x200 93 ; 60x60 8
overflow of 40 that fills over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 50x0 - ; 300x200 - ; 150x200 - ; 60x60 -
overflow from 120 over words: w 120 120 h 10 10 ; w 120 120 h 10 10 | 120x10 8 ; 50x10 8 ; 120x10 8 ; 150x10 8 ; 60x60 8
overflow from 120 over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
a size of 70 by 30 over words: w 70 70 h 30 30 ; w 70 70 h 30 30 | 70x30 18 ; 50x30 13 ; 70x30 18 ; 150x30 18 ; 60x60 8
a size of 70 by 30 over nothing: w 70 70 h 30 30 ; w 70 70 h 30 30 | 70x30 - ; 50x30 - ; 70x30 - ; 150x30 - ; 60x60 -
free along both over words: w 20 100 h 10 10 ; w 20 100 h 10 10 | 100x10 8 ; 50x10 8 ; 100x10 8 ; 150x10 8 ; 60x60 33
free along both over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
free in height over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 28
free in height over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
turned by a quarter over words: w 10 10 h 20 100 ; w 20 20 h 20 100 | 10x100 - ; 10x100 - ; 10x100 - ; 150x100 - ; 60x60 -
turned by a quarter over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
turned by a half over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
turned by a half over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
fitted over words: w 100 100 h 10 10 ; w 500 500 h 5 5 | 100x10 8 ; 50x5 8 ; 100x10 8 ; 150x15 8 ; 60x60 8
fitted over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
scaled down over words: w 100 100 h 10 10 ; w 100 100 h 5 5 | 100x10 8 ; 50x5 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
scaled down over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
moved by a half over words: w 20 100 h 10 10 ; w 20 100 h 20 20 | 100x10 8 ; 50x20 8 ; 100x10 8 ; 150x10 8 ; 60x60 8
moved by a half over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 0x0 - ; 0x0 - ; 150x0 - ; 60x60 -
inset by an animation over words: w 40 120 h 17 17 ; w 40 120 h 47 47 | 120x17 11 ; 50x47 11 ; 120x17 11 ; 150x17 11 ; 60x60 11
inset by an animation over nothing: w 20 20 h 7 7 ; w 20 20 h 7 7 | 20x7 - ; 20x7 - ; 20x7 - ; 150x7 - ; 60x60 -
half of the height by an animation over words: w 20 100 h 5 5 ; w 20 100 h 10 10 | 100x5 8 ; 50x10 8 ; 300x5 8 ; 150x5 8 ; 60x60 8
half of the height by an animation over nothing: w 0 0 h 0 0 ; w 0 0 h 0 0 | 0x0 - ; 50x0 - ; 300x0 - ; 150x0 - ; 60x60 -
a container over words: w 40 120 h 26 26 ; w 40 120 h 56 56 | 120x26 14 ; 50x56 14 ; 120x26 14 ; 150x26 14 ; 60x60 14
a container over nothing: w 20 20 h 16 16 ; w 20 20 h 16 16 | 20x16 - ; 50x16 - ; 300x200 - ; 150x200 - ; 60x60 -
a container that aligns over words: w 40 120 h 26 26 ; w 40 120 h 56 56 | 120x26 14 ; 50x56 14 ; 300x200 188 ; 150x200 188 ; 60x60 28
a container that aligns over nothing: w 20 20 h 16 16 ; w 20 20 h 16 16 | 20x16 - ; 50x16 - ; 300x200 - ; 150x200 - ; 60x60 -
a container of a width over words: w 76 76 h 36 36 ; w 76 76 h 56 56 | 76x36 14 ; 50x56 14 ; 76x36 14 ; 150x26 14 ; 60x60 14
a container of a width over nothing: w 76 76 h 16 16 ; w 76 76 h 16 16 | 76x16 - ; 50x16 - ; 76x200 - ; 150x200 - ; 60x60 -
a container of a height that aligns over words: w 40 120 h 49 49 ; w 40 120 h 49 49 | 120x49 25.5 ; 50x49 14 ; 300x49 25.5 ; 150x49 25.5 ; 60x60 21
a container of a height that aligns over nothing: w 20 20 h 49 49 ; w 20 20 h 49 49 | 20x49 - ; 50x49 - ; 300x49 - ; 150x49 - ; 60x60 -
a container of a size over words: w 76 76 h 49 49 ; w 76 76 h 49 49 | 76x49 14 ; 50x49 14 ; 76x49 14 ; 150x49 14 ; 60x60 14
a container of a size over nothing: w 76 76 h 49 49 ; w 76 76 h 49 49 | 76x49 - ; 50x49 - ; 76x49 - ; 150x49 - ; 60x60 -
a container of a widest over words: w 40 66 h 46 46 ; w 40 66 h 56 56 | 66x46 14 ; 50x56 14 ; 66x46 14 ; 150x26 14 ; 60x60 14
a container of a widest over nothing: w 36 36 h 16 16 ; w 36 36 h 16 16 | 66x16 - ; 50x16 - ; 66x200 - ; 150x200 - ; 60x60 -
";
