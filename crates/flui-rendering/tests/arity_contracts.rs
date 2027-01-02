//! End-to-end layout and paint contracts for `Optional`, `Exact<N>` (`Fin<N>`),
//! `AtLeast<N>` and `flui_foundation::Range<MIN, MAX>`.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{AtLeast, Exact, Fin, Leaf, Optional, Variable};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintAnchor, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{RenderReads, RenderTester, box_node};
use flui_rendering::traits::RenderBox;

/// A 20x10 leaf probe that records the global paint anchor it was painted at.
#[derive(Clone, Debug)]
struct PaintedProbe(Rc<Cell<Option<PaintAnchor>>>);

impl flui_foundation::inspect::Inspect for PaintedProbe {
    fn kind(&self) -> &'static str {
        "PaintedProbe"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for PaintedProbe {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constrain(Size::new(20.0, 10.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.0.set(ctx.paint_anchor());
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(Color::BLUE));
    }
}

#[derive(Debug)]
struct OptionalFrame {
    custom_paint_offset: Option<Offset>,
    own_space: bool,
    saw_child_in_paint: Rc<Cell<bool>>,
}

impl flui_foundation::inspect::Inspect for OptionalFrame {
    fn kind(&self) -> &'static str {
        "OptionalFrame"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for OptionalFrame {
    type Arity = Optional;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Optional, BoxParentData>,
    ) -> RenderResult<Size> {
        if ctx.has_children() {
            let child = ctx.layout_child(0, ctx.loosen())?;
            ctx.position_child(0, Offset::new(7.0, 9.0));
            Ok(ctx.constrain(Size::new(child.width + 14.0, child.height + 18.0)))
        } else {
            Ok(ctx.constrain(Size::new(14.0, 18.0)))
        }
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Optional>) {
        self.saw_child_in_paint.set(ctx.has_child());
        if let Some(at) = self.custom_paint_offset {
            ctx.paint_child_at(at);
        } else if self.own_space {
            ctx.paint_child_in_own_space(flui_layer::StaysWithin::ALWAYS);
        } else {
            ctx.paint_child();
        }
    }
}

/// An `Optional` render object lays out and paints cleanly with zero children or one child.
///
/// Red-check: skip splicing the optional child in `PaintContext::<Optional>::paint_child`.
/// ```diff
/// src/context/paint.rs
///      /// Splices the optional child at its laid-out offset when attached.
///      pub fn paint_child(&mut self) {
///          if self.child_count > 0 {
/// -            self.rec.child(0, None);
///          }
///      }
/// ```
#[test]
fn optional_arity_lays_out_and_paints_zero_or_one_child() {
    let saw_empty = Rc::new(Cell::new(true));
    let empty_frame = RenderTester::mount(box_node(OptionalFrame {
        custom_paint_offset: None,
        own_space: false,
        saw_child_in_paint: Rc::clone(&saw_empty),
    }))
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert!(!saw_empty.get());
    assert_eq!(
        empty_frame.only::<OptionalFrame>().expect("root").size,
        Some(Size::new(14.0, 18.0))
    );

    let anchor = Rc::new(Cell::new(None));
    let saw_one = Rc::new(Cell::new(false));
    let with_child = RenderTester::mount(
        box_node(OptionalFrame {
            custom_paint_offset: None,
            own_space: false,
            saw_child_in_paint: Rc::clone(&saw_one),
        })
        .child(box_node(PaintedProbe(Rc::clone(&anchor)))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert!(saw_one.get());
    assert_eq!(
        with_child.only::<OptionalFrame>().expect("root").size,
        Some(Size::new(34.0, 28.0))
    );
    assert!(
        !with_child.draw_list().is_empty(),
        "the optional child was painted into the frame"
    );

    let shifted_probe = Rc::new(Cell::new(None));
    let shifted_frame = RenderTester::mount(
        box_node(OptionalFrame {
            custom_paint_offset: Some(Offset::new(12.0, 15.0)),
            own_space: false,
            saw_child_in_paint: Rc::new(Cell::new(false)),
        })
        .child(box_node(PaintedProbe(Rc::clone(&shifted_probe)))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert!(!shifted_frame.draw_list().is_empty());

    let own_space_frame = RenderTester::mount(
        box_node(OptionalFrame {
            custom_paint_offset: None,
            own_space: true,
            saw_child_in_paint: Rc::new(Cell::new(false)),
        })
        .child(box_node(PaintedProbe(Rc::new(Cell::new(None))))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert!(!own_space_frame.draw_list().is_empty());
}

#[derive(Debug)]
struct SplitPair {
    recorded_geometries: Rc<Cell<(Option<Size>, Option<Size>)>>,
}

impl flui_foundation::inspect::Inspect for SplitPair {
    fn kind(&self) -> &'static str {
        "SplitPair"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for SplitPair {
    type Arity = Exact<2>;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Exact<2>, BoxParentData>,
    ) -> RenderResult<Size> {
        const LEFT: Fin<2> = Fin::<2>::at::<0>();
        const RIGHT: Fin<2> = Fin::<2>::at::<1>();

        let loose = ctx.loosen();
        let left_size = ctx.layout_exact_child(LEFT, loose)?;
        let right_size = ctx.layout_exact_child(RIGHT, loose)?;
        ctx.position_exact_child(LEFT, Offset::ZERO);
        ctx.position_exact_child(RIGHT, Offset::new(left_size.width + 4.0, 0.0));
        self.recorded_geometries.set((
            ctx.exact_child_geometry(LEFT).copied(),
            ctx.exact_child_geometry(RIGHT).copied(),
        ));
        assert!(ctx.exact_child_parent_data_mut(LEFT).is_some());
        assert!(ctx.exact_child_parent_data(LEFT).is_some());
        assert!(ctx.exact_child_parent_data(RIGHT).is_none());
        Ok(ctx.constrain(Size::new(
            left_size.width + 4.0 + right_size.width,
            left_size.height.max(right_size.height),
        )))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Exact<2>>) {
        ctx.paint_exact_child(Fin::<2>::at::<0>());
        ctx.paint_exact_child_at(Fin::<2>::at::<1>(), Offset::new(24.0, 0.0));
        ctx.paint_exact_child_in_own_space(Fin::<2>::at::<0>(), flui_layer::StaysWithin::ALWAYS);
    }
}

#[test]
fn exact_arity_lays_out_and_paints_bounded_fin_slots() {
    let geometries = Rc::new(Cell::new((None, None)));
    let left_painted = Rc::new(Cell::new(false));
    let right_painted = Rc::new(Cell::new(false));

    #[derive(Debug)]
    struct FlagLeaf(Rc<Cell<bool>>);
    impl flui_foundation::inspect::Inspect for FlagLeaf {
        fn kind(&self) -> &'static str {
            "FlagLeaf"
        }
        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for FlagLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> RenderResult<Size> {
            Ok(ctx.constrain(Size::new(20.0, 10.0)))
        }
        fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
            self.0.set(true);
            let size = ctx.size();
            ctx.canvas().draw_rect(
                Rect::from_origin_size(Point::ZERO, size),
                &Paint::fill(Color::GREEN),
            );
        }
    }

    let frame = RenderTester::mount(
        box_node(SplitPair {
            recorded_geometries: Rc::clone(&geometries),
        })
        .children([
            box_node(FlagLeaf(Rc::clone(&left_painted))),
            box_node(FlagLeaf(Rc::clone(&right_painted))),
        ]),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();

    assert_eq!(
        frame.only::<SplitPair>().expect("root").size,
        Some(Size::new(44.0, 10.0))
    );
    assert_eq!(
        geometries.get(),
        (Some(Size::new(20.0, 10.0)), Some(Size::new(20.0, 10.0)))
    );
    assert!(left_painted.get() && right_painted.get());
}

#[test]
fn at_least_and_range_arities_paint_through_multi_child_context() {
    #[derive(Debug)]
    struct BoundedRow(Rc<Cell<usize>>);
    impl flui_foundation::inspect::Inspect for BoundedRow {
        fn kind(&self) -> &'static str {
            "BoundedRow"
        }
        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for BoundedRow {
        type Arity = flui_foundation::Range<1, 2>;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Self::Arity, BoxParentData>,
        ) -> RenderResult<Size> {
            let mut x = 0.0;
            for i in 0..ctx.child_count() {
                let sz = ctx.layout_child(i, ctx.loosen())?;
                ctx.position_child(i, Offset::new(x, 0.0));
                x += sz.width;
            }
            self.0.set(ctx.child_count());
            Ok(ctx.constrain(Size::new(x, 10.0)))
        }

        fn paint(&self, ctx: &mut PaintContext<'_, Self::Arity>) {
            ctx.paint_children();
            ctx.paint_children_reverse();
        }
    }

    #[derive(Debug)]
    struct MinOneStack;
    impl flui_foundation::inspect::Inspect for MinOneStack {
        fn kind(&self) -> &'static str {
            "MinOneStack"
        }
        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for MinOneStack {
        type Arity = AtLeast<1>;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, AtLeast<1>, BoxParentData>,
        ) -> RenderResult<Size> {
            let mut width = 0.0_f64;
            for i in 0..ctx.child_count() {
                let sz = ctx.layout_child(i, ctx.loosen())?;
                ctx.position_child(i, Offset::ZERO);
                width = width.max(sz.width);
            }
            Ok(ctx.constrain(Size::new(width, 10.0)))
        }

        fn paint(&self, ctx: &mut PaintContext<'_, AtLeast<1>>) {
            ctx.paint_child(0);
            ctx.paint_child_at(0, Offset::new(2.0, 0.0));
            ctx.paint_child_in_own_space(0, flui_layer::StaysWithin::ALWAYS);
        }
    }

    let seen = Rc::new(Cell::new(0));
    let row = RenderTester::mount(box_node(BoundedRow(Rc::clone(&seen))).children([
        box_node(PaintedProbe(Rc::new(Cell::new(None)))),
        box_node(PaintedProbe(Rc::new(Cell::new(None)))),
    ]))
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert_eq!(seen.get(), 2);
    assert_eq!(
        row.only::<BoundedRow>().expect("root").size,
        Some(Size::new(40.0, 10.0))
    );

    let stack = RenderTester::mount(
        box_node(MinOneStack).child(box_node(PaintedProbe(Rc::new(Cell::new(None))))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    assert_eq!(
        stack.only::<MinOneStack>().expect("root").size,
        Some(Size::new(20.0, 10.0))
    );
    let _ = Variable;
}
