//! Public-API tests for [`LayoutBuilder`].
//!
//! These drive the widget through the real `flui-widgets` surface and a real
//! frame of a UI runtime, mounted by the scenario tester. The
//! `flui-view` unit tests cover the seam's internals; this file covers what an
//! app author can actually observe.
//!
//! # Scenarios
//!
//! Expected values are fixed by the documented contract, not by running the
//! code first: the builder sees the parent's size, a zero-area layout does not
//! crash, and a size change does not require a rebuild.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::Size;
use flui_objects::RenderLayoutBuilder;
use flui_rendering::constraints::BoxConstraints;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;

// Exercise the public prelude import path: if `LayoutBuilder` were not exported
// from `flui_widgets::prelude`, this file would not compile.
use flui_rendering::delegates::{MultiChildLayoutContext, MultiChildLayoutDelegate};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{ConstrainedBox, CustomMultiChildLayout, LayoutId, Padding, SizedBox};

/// A builder that records the constraints it was handed.
fn recorder(
    log: Rc<RefCell<Vec<BoxConstraints>>>,
) -> impl Fn(&dyn BuildContext, BoxConstraints) -> SizedBox + 'static {
    move |_ctx, constraints| {
        log.borrow_mut().push(constraints);
        SizedBox::new(constraints.max_width / 2.0, constraints.max_height / 2.0)
    }
}

/// Changing the constraints re-invokes the builder and relays the child out —
/// in the frame the change lands, not the one after.
///
/// Loose constraints throughout, so the child's size (`biggest / 2`) actually
/// discriminates: under tight constraints the child would be stretched to fill
/// and the assertion would hold for the wrong reason.
#[test]
pub(crate) fn layout_builder_constraint_change_rebuilds_in_the_same_frame() {
    let log = Rc::new(RefCell::new(Vec::new()));

    let bounds = |w: f64, h: f64| BoxConstraints::new(0.0, w, 0.0, h);

    let view = |width: f64, height: f64| {
        Constrain::loose(Size::new(400.0, 400.0)).child(
            ConstrainedBox::new(bounds(width, height))
                .child(LayoutBuilder::new(recorder(Rc::clone(&log)))),
        )
    };
    let mut t = Tester::mount(view(200.0, 100.0));
    assert_eq!(log.borrow().len(), 1);
    assert_eq!(
        builder_size(&mut t),
        Size::new(100.0, 50.0),
        "first frame: constrain(biggest/2)"
    );

    // A new root imposes different constraints on the same LayoutBuilder.
    t.replace_root(view(80.0, 60.0));

    let seen = log.borrow().clone();
    assert_eq!(
        seen.last().copied(),
        Some(bounds(80.0, 60.0)),
        "the builder must re-run under the NEW constraints"
    );
    // Documented behavior (ADR-0017): `replace_root` both rebuilds the widget
    // and changes the constraints, so FLUI invokes the builder twice this frame —
    // once in the leading `build_scope` with the last-published constraints, once
    // in the layout<->build fixpoint with the fresh ones. A design that defers
    // all building to layout would invoke it once. Both
    // paint the same final child; the builder must be a pure function of its
    // inputs. Pinned here so a change to that behavior is deliberate.
    assert_eq!(
        seen.len(),
        2,
        "one mount build plus one rebuild with fresh constraints"
    );

    assert_eq!(
        builder_size(&mut t),
        Size::new(40.0, 30.0),
        "the builder node follows its rebuilt child, in the same frame"
    );
    // The boxes under the fixture are the `ConstrainedBox`, then the builder's child.
    let child = boxes_under_fixture(&mut t)
        .last()
        .and_then(|child| child.size);
    assert_eq!(
        child,
        Some(Size::new(40.0, 30.0)),
        "the rebuilt child (biggest/2) must be laid out in the same frame"
    );
    t.finish();
}

/// The size of the one `LayoutBuilder` the view forms.
fn builder_size(t: &mut Tester) -> Size {
    t.frame()
        .only::<RenderLayoutBuilder>()
        .expect("the view forms one LayoutBuilder")
        .size
        .expect("the builder is laid out")
}

/// `depth` nested `LayoutBuilder`s around a 30×20 leaf; every builder run
/// counts into `runs`. Each level builds a fresh view, so a rebuilt level
/// hands its inner builder a new one.
fn nested(depth: usize, runs: Rc<Cell<usize>>) -> BoxedView {
    if depth == 0 {
        return SizedBox::new(30.0, 20.0).boxed();
    }
    LayoutBuilder::new(move |_ctx, _constraints| {
        runs.set(runs.get() + 1);
        nested(depth - 1, Rc::clone(&runs))
    })
    .boxed()
}

/// The view `make` builds, wrapped in `nesting` pass-through `LayoutBuilder`s.
pub(crate) fn inside_layout_builders(nesting: usize, make: Rc<dyn Fn() -> BoxedView>) -> BoxedView {
    if nesting == 0 {
        return make();
    }
    LayoutBuilder::new(move |_ctx, _constraints| {
        inside_layout_builders(nesting - 1, Rc::clone(&make))
    })
    .boxed()
}

/// Nesting costs the fixpoint one pass per level, and none of those passes
/// counts against its bound (ADR-0308): sixteen nested builders settle on
/// their first frame, and again in the frame a rebuild above them hands each
/// level a new view, a level a pass.
#[test]
pub(crate) fn nested_layout_builders_settle_on_their_first_frame() {
    const DEPTH: usize = 16;
    let runs = Rc::new(Cell::new(0));
    let view = || Constrain::loose(Size::new(400.0, 400.0)).child(nested(DEPTH, Rc::clone(&runs)));
    let mut t = Tester::mount(view());
    assert_eq!(
        runs.get(),
        DEPTH,
        "each builder ran once, under stable constraints"
    );
    assert_eq!(
        leaf_size(&mut t),
        Size::new(30.0, 20.0),
        "the innermost leaf is laid out"
    );
    let builders = t.frame().render_all::<RenderLayoutBuilder>();
    assert_eq!(builders.len(), DEPTH, "one render object a level");
    assert_eq!(
        builders[0].size,
        Some(Size::new(30.0, 20.0)),
        "the outermost level"
    );

    // The root's new view rebuilds the outer level in the frame's build; each
    // inner level then waits for its own scope's drain in the next pass.
    t.replace_root(view());
    assert_eq!(
        runs.get(),
        2 * DEPTH,
        "every level rebuilt once more, in the same frame"
    );
    assert_eq!(leaf_size(&mut t), Size::new(30.0, 20.0));
    t.finish();
}

/// The size of the one sized box the view forms below its builders.
fn leaf_size(t: &mut Tester) -> Size {
    let [leaf] = boxes_under_fixture(t)[..] else {
        panic!("the view forms one leaf");
    };
    leaf.size.expect("the leaf is laid out")
}

/// A resize settles nested builders whose output depends on their
/// constraints one level a pass: each level pads each side by an eighth of
/// its width, so a level's constraints change again in every pass until the
/// level above it has settled, by an amount far above rounding at every
/// depth. Those repeats are explained by the level above rebuilding in the
/// pass before, and are not charged (ADR-0308): fourteen levels take more
/// passes than the bound on charged ones.
#[test]
pub(crate) fn nested_constraint_dependent_layout_builders_settle_after_a_resize() {
    const DEPTH: usize = 14;
    fn level(i: usize, widths: Rc<RefCell<Vec<f64>>>) -> BoxedView {
        if i == DEPTH {
            return SizedBox::new(10.0, 10.0).boxed();
        }
        LayoutBuilder::new(move |_ctx, constraints: BoxConstraints| {
            widths.borrow_mut()[i] = constraints.max_width;
            Padding::symmetric(constraints.max_width / 8.0, 0.0)
                .child(level(i + 1, Rc::clone(&widths)))
        })
        .boxed()
    }
    let widths = Rc::new(RefCell::new(vec![f64::NAN; DEPTH]));
    // One chain view throughout: the resize, not a new view, drives it.
    let chain = level(0, Rc::clone(&widths));
    let bounds = |w: f64| BoxConstraints::new(0.0, w, 0.0, 100.0);
    let view = |width: f64, chain: BoxedView| {
        Constrain::loose(Size::new(400.0, 400.0))
            .child(ConstrainedBox::new(bounds(width)).child(chain))
    };
    let mut t = Tester::mount(view(300.0, chain.clone()));
    t.replace_root(view(400.0, chain));

    let mut expected = 400.0_f64;
    let seen = widths.borrow().clone();
    for (i, width) in seen.into_iter().enumerate() {
        assert!(
            (width - expected).abs() < 1e-9,
            "level {i} last built for max width {width}, expected {expected}"
        );
        expected -= 2.0 * (expected / 8.0);
    }
    t.finish();
}

/// A builder whose output changes its own constraints never settles. The
/// frame stops after a bounded number of builds, logs one error and paints
/// the last laid-out tree, in a debug build too: it is application content,
/// not a FLUI invariant (ADR-0308, `docs/PANIC-POLICY.md`).
#[test]
pub(crate) fn a_layout_builder_feeding_its_own_constraints_paints_without_panicking() {
    /// Hands its one child loose constraints whose width alternates on
    /// every layout, so each rebuild of the child (which relays out this
    /// parent, the child being no relayout boundary) changes them again.
    #[derive(Default)]
    struct Alternating {
        layouts: Cell<u32>,
    }
    impl Alternating {
        fn next_width(&self) -> f64 {
            if self.layouts.get().is_multiple_of(2) {
                100.0
            } else {
                200.0
            }
        }
    }
    /// Names the width the next layout hands down, which is all the count decides: the
    /// configuration record prints a delegate, and the count itself differs between the
    /// retained tree and a cold rebuild that settles at the same width.
    impl std::fmt::Debug for Alternating {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Alternating")
                .field("next_width", &self.next_width())
                .finish()
        }
    }
    impl MultiChildLayoutDelegate for Alternating {
        fn perform_layout(
            &self,
            context: &mut dyn MultiChildLayoutContext,
            _parent_size: Size,
        ) -> flui_rendering::RenderResult<()> {
            let width = self.next_width();
            self.layouts.set(self.layouts.get().wrapping_add(1));
            context.layout_child("builder", BoxConstraints::new(0.0, width, 0.0, 50.0))?;
            context.position_child("builder", flui_foundation::geometry::Offset::ZERO);
            Ok(())
        }

        fn should_relayout(&self, _old: &dyn MultiChildLayoutDelegate) -> bool {
            false
        }
    }

    let runs = Rc::new(Cell::new(0_usize));
    let builds = Rc::clone(&runs);
    let mut t = Tester::mount(Constrain::loose(Size::new(400.0, 400.0)).child(
        CustomMultiChildLayout::new(
            Alternating::default(),
            (LayoutId::new(
                "builder",
                LayoutBuilder::new(move |_ctx, constraints: BoxConstraints| {
                    builds.set(builds.get() + 1);
                    SizedBox::new(constraints.max_width, 20.0)
                }),
            ),),
        ),
    ));
    // One first build, then one charged rebuild per pass up to the bound of
    // ten charged passes. The mount's second frame finds no dirty element or
    // render object and is skipped, so the count is the first frame's.
    let mounted = runs.get();
    assert!(
        (2..=11).contains(&mounted),
        "the builder ran {mounted} times: it must keep rebuilding, and stop at the bound"
    );
    let child = leaf_size(&mut t);
    assert!(
        [100.0, 200.0].contains(&child.width),
        "the last laid-out tree is painted: {child:?}"
    );
    t.finish();
}
