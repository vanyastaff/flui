//! `SliverLayoutBuilder`: what rebuilds it, the geometry it takes from the
//! sliver it builds, and, over both layout builders, a rebuild requested from
//! inside the layout a builder caused.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{EdgeInsets, Size};
use flui_objects::{CrossAxisAlignment, RenderSliverLayoutBuilder, RenderSliverToBoxAdapter};
use flui_painting::Alignment;
use flui_painting::typography::TextBaseline;
use flui_rendering::constraints::{BoxConstraints, SliverConstraints};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::RenderBox;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason, ViewExt};
use flui_widgets::{
    Align, Column, CustomScrollView, LayoutBuilder, Padding, Row, ScrollController, ScrollView,
    SingleChildScrollView, SizedBox, SliverLayoutBuilder, SliverLayoutDimensions,
    SliverToBoxAdapter, Text,
};

/// The window the scroll views fill.
const WINDOW: Size = Size::new(300.0, 400.0);

/// A scroll view of `sliver` and, after it, a 50-pixel sliver of the text
/// `After`, driven by `controller`, in a window of `size`.
fn scroll_view(size: Size, controller: &ScrollController, sliver: BoxedView) -> impl IntoView {
    Constrain::tight(size).child(
        CustomScrollView::new((
            sliver,
            SliverToBoxAdapter::new()
                .child(SizedBox::new(size.width, 50.0).child(Text::new("After"))),
        ))
        .controller(controller.clone()),
    )
}

/// A sliver of a box `extent` long.
fn tall_sliver(extent: f64) -> SliverToBoxAdapter {
    SliverToBoxAdapter::new().child(SizedBox::new(WINDOW.width, extent))
}

/// A builder built from its dimensions runs once while its scroll view
/// scrolls and while its parent hands the same builder down again, and again,
/// with the new cross-axis extent, when the window is resized: a scroll
/// changes its constraints and not its dimensions (Flutter #168064). A
/// parent that hands down another closure has it build the sliver.
#[test]
fn a_sliver_layout_builder_rebuilds_only_when_its_dimensions_change() {
    let seen = Rc::new(RefCell::new(Vec::<SliverLayoutDimensions>::new()));
    let builder = {
        let seen = Rc::clone(&seen);
        SliverLayoutBuilder::new(move |_ctx, dimensions| {
            seen.borrow_mut().push(dimensions);
            tall_sliver(1_000.0)
        })
    };
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(WINDOW, &controller, builder.clone().boxed()));
    assert_eq!(seen.borrow().len(), 1, "built on the first frame");
    assert_eq!(seen.borrow()[0].cross_axis_extent, WINDOW.width);
    assert_eq!(seen.borrow()[0].viewport_main_axis_extent, WINDOW.height);

    controller.jump_to(120.0).expect("not during a build");
    t.pump();
    controller.jump_to(240.0).expect("not during a build");
    t.pump();
    assert_eq!(
        controller.position().extents_snapshot().pixels,
        240.0,
        "premise: the view scrolled"
    );
    assert_eq!(seen.borrow().len(), 1, "a scroll does not rebuild it");

    // The same builder handed down again in the same window: nothing changed.
    t.replace_root(scroll_view(WINDOW, &controller, builder.clone().boxed()));
    assert_eq!(
        seen.borrow().len(),
        1,
        "a parent rebuild with the same builder does not rebuild it"
    );

    // The same builder in a narrower window: only the dimensions changed.
    let narrower = Size::new(200.0, WINDOW.height);
    t.replace_root(scroll_view(narrower, &controller, builder.boxed()));
    let runs = seen.borrow().clone();
    assert_eq!(runs.len(), 2, "a resize rebuilds it once");
    assert_eq!(runs[1].cross_axis_extent, narrower.width);

    // Another closure of the same constructor, with the dimensions unchanged.
    let replacement = Rc::new(Cell::new(0));
    let builder = {
        let replacement = Rc::clone(&replacement);
        SliverLayoutBuilder::new(move |_ctx, _dimensions| {
            replacement.set(replacement.get() + 1);
            tall_sliver(1_000.0)
        })
    };
    t.replace_root(scroll_view(narrower, &controller, builder.boxed()));
    assert_eq!(replacement.get(), 1, "a new builder builds the sliver");
    assert_eq!(seen.borrow().len(), 2, "and the old one is not run");
    t.finish();
}

/// A builder built from its whole constraints runs again on each scroll step,
/// with the scroll offset the step reached, and so does one rebuilt into this
/// form from the other. A parent that hands down another closure of this form
/// has it build the sliver.
#[test]
fn a_sliver_layout_builder_of_constraints_rebuilds_on_a_scroll() {
    let seen = Rc::new(RefCell::new(Vec::<SliverConstraints>::new()));
    let builder = {
        let seen = Rc::clone(&seen);
        SliverLayoutBuilder::of_constraints(move |_ctx, constraints| {
            seen.borrow_mut().push(constraints);
            tall_sliver(1_000.0)
        })
    };
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(WINDOW, &controller, builder.boxed()));
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(seen.borrow()[0].scroll_offset, 0.0);

    for (step, offset) in [120.0, 240.0].into_iter().enumerate() {
        controller.jump_to(offset).expect("not during a build");
        t.pump();
        let runs = seen.borrow().clone();
        assert_eq!(runs.len(), step + 2, "rebuilt on scroll step {step}");
        assert_eq!(
            runs.last().map(|constraints| constraints.scroll_offset),
            Some(offset)
        );
    }
    t.finish();

    // A builder rebuilt from `new` into `of_constraints` compares its whole
    // constraints from then on.
    let runs = Rc::new(Cell::new(0));
    let counting = |runs: &Rc<Cell<u32>>| {
        let runs = Rc::clone(runs);
        move || runs.set(runs.get() + 1)
    };
    let controller = ScrollController::new();
    let count = counting(&runs);
    let mut t = Tester::mount(scroll_view(
        WINDOW,
        &controller,
        SliverLayoutBuilder::new(move |_ctx, _dimensions| {
            count();
            tall_sliver(1_000.0)
        })
        .boxed(),
    ));
    let count = counting(&runs);
    t.replace_root(scroll_view(
        WINDOW,
        &controller,
        SliverLayoutBuilder::of_constraints(move |_ctx, _constraints| {
            count();
            tall_sliver(1_000.0)
        })
        .boxed(),
    ));
    assert_eq!(runs.get(), 2, "built for the mount and for the new builder");
    controller.jump_to(120.0).expect("not during a build");
    t.pump();
    assert_eq!(runs.get(), 3, "the switched builder rebuilds on a scroll");

    // Another closure of the same constructor, with the constraints unchanged.
    let count = counting(&runs);
    t.replace_root(scroll_view(
        WINDOW,
        &controller,
        SliverLayoutBuilder::of_constraints(move |_ctx, _constraints| {
            count();
            tall_sliver(1_000.0)
        })
        .boxed(),
    ));
    assert_eq!(runs.get(), 4, "a new builder builds the sliver");
    t.finish();
}

/// A builder of its dimensions that a scroll did not rebuild, switched to a
/// builder of its whole constraints in the frame that scrolls back to the
/// offset it was built at, builds its sliver for that offset, once. A frame's
/// build defers the switched builder to the layout-builder pass, which runs
/// after the layout has published the constraints of that offset, so it
/// never builds from the scrolled constraints the last frame published.
#[test]
fn a_sliver_layout_builder_switched_to_its_constraints_builds_for_its_offset() {
    let built = Rc::new(RefCell::new(Vec::<Option<f64>>::new()));
    let controller = ScrollController::new();
    let dimensions = {
        let built = Rc::clone(&built);
        SliverLayoutBuilder::new(move |_ctx, _dimensions| {
            built.borrow_mut().push(None);
            tall_sliver(1_000.0)
        })
    };
    let mut t = Tester::mount(scroll_view(WINDOW, &controller, dimensions.boxed()));
    controller.jump_to(100.0).expect("not during a build");
    t.pump();
    assert_eq!(
        *built.borrow(),
        [None],
        "premise: a scroll does not rebuild it"
    );

    // The jump back and the switch reach the same frame.
    controller.jump_to(0.0).expect("not during a build");
    let constraints = {
        let built = Rc::clone(&built);
        SliverLayoutBuilder::of_constraints(move |_ctx, constraints| {
            built.borrow_mut().push(Some(constraints.scroll_offset));
            tall_sliver(1_000.0)
        })
    };
    t.replace_root(scroll_view(WINDOW, &controller, constraints.boxed()));
    t.pump();
    assert_eq!(controller.position().extents_snapshot().pixels, 0.0);
    assert_eq!(
        *built.borrow(),
        [None, Some(0.0)],
        "one build, for the offset it is laid out at"
    );
    t.finish();
}

/// A builder of its dimensions switched to a builder of its whole
/// constraints at the offset it rests at builds once, though the sliver it
/// builds lays the builder out again: the build the switch asks for records
/// the constraints it read, so the layout that follows finds them unchanged.
#[test]
fn a_sliver_layout_builder_switched_at_rest_builds_once() {
    let built = Rc::new(RefCell::new(Vec::<Option<f64>>::new()));
    let controller = ScrollController::new();
    let dimensions = {
        let built = Rc::clone(&built);
        SliverLayoutBuilder::new(move |_ctx, _dimensions| {
            built.borrow_mut().push(None);
            tall_sliver(1_000.0)
        })
    };
    let mut t = Tester::mount(scroll_view(WINDOW, &controller, dimensions.boxed()));
    controller.jump_to(100.0).expect("not during a build");
    t.pump();
    assert_eq!(
        *built.borrow(),
        [None],
        "premise: a scroll does not rebuild it"
    );

    // A sliver of another extent, so the built child marks the builder for
    // layout again in the frame of the switch.
    let constraints = {
        let built = Rc::clone(&built);
        SliverLayoutBuilder::of_constraints(move |_ctx, constraints| {
            built.borrow_mut().push(Some(constraints.scroll_offset));
            tall_sliver(900.0)
        })
    };
    t.replace_root(scroll_view(WINDOW, &controller, constraints.boxed()));
    t.pump();
    assert_eq!(controller.position().extents_snapshot().pixels, 100.0);
    assert_eq!(
        *built.borrow(),
        [None, Some(100.0)],
        "one build for the switch"
    );
    t.finish();
}

/// The builder's sliver geometry is that of the sliver it built, so the
/// sliver after it starts where the built one ends.
#[test]
fn a_sliver_layout_builder_adopts_its_child_geometry() {
    const EXTENT: f64 = 150.0;
    let controller = ScrollController::new();
    let builder = SliverLayoutBuilder::new(|_ctx, _dimensions| tall_sliver(EXTENT));
    let mut t = Tester::mount(scroll_view(WINDOW, &controller, builder.boxed()));
    let (built, adapters) = {
        let mut frame = t.frame();
        let built = frame
            .only::<RenderSliverLayoutBuilder>()
            .expect("one sliver layout builder")
            .sliver
            .expect("the builder is laid out");
        let adapters = frame
            .render_all::<RenderSliverToBoxAdapter>()
            .into_iter()
            .map(|adapter| adapter.sliver.expect("each adapter is laid out"))
            .collect::<Vec<_>>();
        (built, adapters)
    };
    assert_eq!(built.scroll_extent, EXTENT);
    assert_eq!(
        adapters.first(),
        Some(&built),
        "the built sliver's geometry"
    );
    assert_eq!(t.rect(&find::text("After")).y, EXTENT);
    t.finish();
}

/// How many rebuilds a [`RequestingView`] asks for from inside its layout.
const REQUESTS: u32 = 2;

/// A stateful view whose leaf asks, from inside its layout, for the view to
/// be rebuilt, once for each of its first [`REQUESTS`] builds.
#[derive(Clone, StatefulView)]
struct RequestingView {
    builds: Rc<Cell<u32>>,
    laid_out: Rc<Cell<u32>>,
}

struct RequestingState {
    rebuild: RebuildHandle,
}

impl StatefulView for RequestingView {
    type State = RequestingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RequestingState {
            rebuild: ctx.rebuild_handle(),
        }
    }
}

impl ViewState<RequestingView> for RequestingState {
    fn build(&self, view: &RequestingView, _ctx: &dyn BuildContext) -> impl IntoView {
        let generation = view.builds.get() + 1;
        view.builds.set(generation);
        RebuildOnLayout {
            generation,
            rebuild: self.rebuild.clone(),
            laid_out: Rc::clone(&view.laid_out),
        }
    }
}

/// A 20-pixel leaf that, laid out for a build of [`RequestingView`] below
/// [`REQUESTS`], asks for the next build.
#[derive(Clone)]
struct RebuildOnLayout {
    generation: u32,
    rebuild: RebuildHandle,
    laid_out: Rc<Cell<u32>>,
}

struct RebuildOnLayoutBox {
    config: RebuildOnLayout,
    /// The build this leaf last asked a rebuild for, so a second layout of
    /// one build asks nothing.
    requested_for: Option<u32>,
}

impl std::fmt::Debug for RebuildOnLayoutBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RebuildOnLayoutBox")
            .field("generation", &self.config.generation)
            .finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for RebuildOnLayoutBox {
    fn kind(&self) -> &'static str {
        "RebuildOnLayoutBox"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RebuildOnLayoutBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let generation = self.config.generation;
        self.config.laid_out.set(generation);
        if generation <= REQUESTS && self.requested_for != Some(generation) {
            self.requested_for = Some(generation);
            self.config.rebuild.schedule(RebuildReason::StateChange);
        }
        Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
    }
}

impl RenderView for RebuildOnLayout {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RebuildOnLayoutBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RebuildOnLayoutBox {
            config: self.clone(),
            requested_for: None,
        }
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        if render_object.config.generation == self.generation {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        render_object.config = self.clone();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl View for RebuildOnLayout {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A rebuild that a builder's child asks for from inside the layout the
/// builder caused is delivered, in that frame or the next, and the one the
/// rebuilt child asks for in its own layout is delivered too (Flutter PR
/// #193331 loses it): the box builder, both forms of the sliver builder, and
/// a sliver builder nested in a box one.
#[test]
fn a_rebuild_requested_during_layout_is_delivered_and_the_next_one_too() {
    type Wrap = fn(RequestingView) -> BoxedView;
    let builders: [(&str, Wrap); 4] = [
        ("LayoutBuilder", |requesting| {
            Constrain::tight(WINDOW)
                .child(LayoutBuilder::new(
                    move |_ctx, _constraints: BoxConstraints| requesting.clone(),
                ))
                .boxed()
        }),
        ("SliverLayoutBuilder::new", |requesting| {
            Constrain::tight(WINDOW)
                .child(CustomScrollView::new((SliverLayoutBuilder::new(
                    move |_ctx, _dimensions| SliverToBoxAdapter::new().child(requesting.clone()),
                ),)))
                .boxed()
        }),
        ("SliverLayoutBuilder::of_constraints", |requesting| {
            Constrain::tight(WINDOW)
                .child(CustomScrollView::new((
                    SliverLayoutBuilder::of_constraints(move |_ctx, _constraints| {
                        SliverToBoxAdapter::new().child(requesting.clone())
                    }),
                )))
                .boxed()
        }),
        (
            "SliverLayoutBuilder::new under a LayoutBuilder",
            |requesting| {
                Constrain::tight(WINDOW)
                    .child(LayoutBuilder::new(
                        move |_ctx, _constraints: BoxConstraints| {
                            let requesting = requesting.clone();
                            CustomScrollView::new((SliverLayoutBuilder::new(
                                move |_ctx, _dimensions| {
                                    SliverToBoxAdapter::new().child(requesting.clone())
                                },
                            ),))
                        },
                    ))
                    .boxed()
            },
        ),
    ];
    for (name, wrap) in builders {
        let builds = Rc::new(Cell::new(0));
        let laid_out = Rc::new(Cell::new(0));
        let mut t = Tester::mount(wrap(RequestingView {
            builds: Rc::clone(&builds),
            laid_out: Rc::clone(&laid_out),
        }));
        t.pump();
        assert_eq!(
            builds.get(),
            REQUESTS + 1,
            "{name}: the first build and one for each request"
        );
        assert_eq!(
            laid_out.get(),
            REQUESTS + 1,
            "{name}: the last build is laid out"
        );
        t.pump();
        assert_eq!(builds.get(), REQUESTS + 1, "{name}: and nothing more");
        t.finish();
    }
}

/// A builder that panics, on its first build or after a successful one, is
/// replaced by the error view, mounted in a box adapter sliver: it is laid
/// out as wide as the viewport, painted, and the sliver after it starts where
/// it ends. Once the builder succeeds again its sliver replaces the error
/// view. Both forms, each rebuilt by what rebuilds it: a resize for the
/// dimensions, a scroll step for the whole constraints.
#[test]
fn a_panicking_sliver_layout_builder_shows_the_error_view_until_it_recovers() {
    const EXTENT: f64 = 150.0;
    type Form = fn(Rc<Cell<bool>>) -> SliverLayoutBuilder;
    let forms: [(&str, Form); 2] = [
        ("new", |fails| {
            SliverLayoutBuilder::new(move |_ctx, _dimensions| {
                assert!(!fails.get(), "a sliver layout builder that fails");
                tall_sliver(EXTENT)
            })
        }),
        ("of_constraints", |fails| {
            SliverLayoutBuilder::of_constraints(move |_ctx, _constraints| {
                assert!(!fails.get(), "a sliver layout builder that fails");
                tall_sliver(EXTENT)
            })
        }),
    ];
    for (form, make) in forms {
        for (when, fails_first) in [("on mount", true), ("after a success", false)] {
            let case = format!("{form}, {when}");
            let fails = Rc::new(Cell::new(fails_first));
            let builder = make(Rc::clone(&fails));
            let controller = ScrollController::new();
            // A long sliver after "After" keeps a range to scroll whatever
            // the builder shows.
            let view = |window: Size| {
                Constrain::tight(window).child(
                    CustomScrollView::new((
                        builder.clone().boxed(),
                        SliverToBoxAdapter::new()
                            .child(SizedBox::new(window.width, 50.0).child(Text::new("After"))),
                        tall_sliver(1_000.0),
                    ))
                    .controller(controller.clone()),
                )
            };
            let mut t = Tester::mount(view(WINDOW));
            // Rebuilds the builder the way its form is rebuilt: the window
            // width and the scroll offset in force after it.
            let rebuild = |t: &mut Tester, step: u32| -> (f64, f64) {
                if form == "new" {
                    let width = WINDOW.width - 10.0 * f64::from(step);
                    let window = Size::new(width, WINDOW.height);
                    t.replace_root(view(window));
                    (width, controller.position().extents_snapshot().pixels)
                } else {
                    let offset = 10.0 * f64::from(step);
                    controller.jump_to(offset).expect("not during a build");
                    t.pump();
                    (
                        WINDOW.width,
                        controller.position().extents_snapshot().pixels,
                    )
                }
            };

            let (width, offset) = if fails_first {
                (WINDOW.width, 0.0)
            } else {
                assert!(
                    t.frame()
                        .render_all::<flui_objects::RenderErrorBox>()
                        .is_empty(),
                    "{case}: premise: the first build succeeds"
                );
                fails.set(true);
                let (width, offset) = rebuild(&mut t, 1);
                assert!(
                    form == "new" || offset > 0.0,
                    "{case}: premise: the step scrolled"
                );
                (width, offset)
            };
            let error = {
                let mut frame = t.frame();
                let mut errors = frame.render_all::<flui_objects::RenderErrorBox>();
                assert_eq!(errors.len(), 1, "{case}: the error view is mounted");
                errors.remove(0)
            };
            let size = error.size.expect("the error view is laid out");
            assert_eq!(size.width, width, "{case}");
            assert!(size.height > offset, "{case}: {size:?}");
            assert_eq!(
                t.rect(&find::text("After")).y,
                size.height - offset,
                "{case}: the next sliver follows it"
            );
            let painted = t.frame().draw_list().iter().any(|command| {
                matches!(command.op, flui_painting::DrawOp::Rect { rect, .. }
                    if rect.width() == size.width)
            });
            assert!(painted, "{case}: the error view paints its box");

            fails.set(false);
            let (_, offset) = rebuild(&mut t, 2);
            assert!(
                form == "new" || offset > 0.0,
                "{case}: premise: the recovering step scrolled"
            );
            assert!(
                t.frame()
                    .render_all::<flui_objects::RenderErrorBox>()
                    .is_empty(),
                "{case}: the recovered builder's sliver replaces the error view"
            );
            assert_eq!(
                t.rect(&find::text("After")).y,
                EXTENT - offset,
                "{case}: and the next sliver follows the built one"
            );
            t.finish();
        }
    }
}

/// Opening a scroll view at a non-zero `initial_scroll_offset` whose content
/// starts with a `SliverLayoutBuilder` (either form) or a `LayoutBuilder`, in a
/// `SliverToBoxAdapter` or in the one box of a `SingleChildScrollView`, must
/// keep that initial scroll offset on frame 1 rather than clamping it to zero
/// during the provisional pass before the builder runs.
#[test]
fn a_scroll_view_over_a_layout_builder_keeps_its_initial_scroll_offset() {
    const INITIAL_OFFSET: f64 = 120.0;
    const AFTER_TOP: f64 = 200.0;
    const TAIL_EXTENT: f64 = 800.0;

    fn built_box() -> impl IntoView {
        flui_widgets::Column::new((
            SizedBox::new(WINDOW.width, AFTER_TOP),
            SizedBox::new(WINDOW.width, 50.0).child(Text::new("Marker")),
            SizedBox::new(WINDOW.width, TAIL_EXTENT),
        ))
    }
    fn box_builder() -> impl IntoView {
        LayoutBuilder::new(|_ctx, _constraints: BoxConstraints| built_box())
    }
    fn slivers(only_sliver: BoxedView, controller: ScrollController) -> BoxedView {
        CustomScrollView::new((only_sliver,))
            .controller(controller)
            .boxed()
    }

    type Opened = fn(ScrollController) -> BoxedView;
    let cases: [(&str, Opened); 5] = [
        ("SliverLayoutBuilder::new", |controller| {
            let sliver = SliverLayoutBuilder::new(|_ctx, _dimensions| {
                SliverToBoxAdapter::new().child(built_box())
            });
            slivers(sliver.boxed(), controller)
        }),
        ("SliverLayoutBuilder::of_constraints", |controller| {
            let sliver = SliverLayoutBuilder::of_constraints(|_ctx, _constraints| {
                SliverToBoxAdapter::new().child(built_box())
            });
            slivers(sliver.boxed(), controller)
        }),
        ("LayoutBuilder in SliverToBoxAdapter", |controller| {
            slivers(
                SliverToBoxAdapter::new().child(box_builder()).boxed(),
                controller,
            )
        }),
        ("LayoutBuilder in SingleChildScrollView", |controller| {
            SingleChildScrollView::new()
                .controller(controller)
                .child(box_builder())
                .boxed()
        }),
        (
            "LayoutBuilder in a fixed box in a loose SingleChildScrollView",
            |controller| {
                let content = SizedBox::new(WINDOW.width, AFTER_TOP + 50.0 + TAIL_EXTENT);
                Align::new(Alignment::TOP_LEFT)
                    .child(
                        SingleChildScrollView::new()
                            .controller(controller)
                            .child(content.child(box_builder())),
                    )
                    .boxed()
            },
        ),
    ];

    for (name, scroll_view) in cases {
        let controller = ScrollController::with_initial_scroll_offset(INITIAL_OFFSET);
        let mut t = Tester::mount(Constrain::tight(WINDOW).child(scroll_view(controller.clone())));
        let pixels = controller.position().extents_snapshot().pixels;
        assert!(
            (pixels - INITIAL_OFFSET).abs() < 0.5,
            "{name}: initial scroll offset must survive first frame (got {pixels}, want {INITIAL_OFFSET})"
        );
        assert_eq!(
            controller.position().extents_snapshot().max_scroll_extent,
            AFTER_TOP + 50.0 + TAIL_EXTENT - WINDOW.height,
            "{name}: what is left to scroll is the built content's"
        );
        let marker_y = t.rect(&find::text("Marker")).y;
        assert!(
            (marker_y - (AFTER_TOP - INITIAL_OFFSET)).abs() < 0.5,
            "{name}: Marker should be painted at {} (got {marker_y})",
            AFTER_TOP - INITIAL_OFFSET
        );
        t.finish();
    }
}

/// A page whose content becomes a box of another fixed size around a new `LayoutBuilder` can be
/// scrolled to its new end in the same frame: the box is as large before the build as after it,
/// so the build lays out nothing above it, and nobody else would tell the scroll view of the new
/// range.
#[test]
fn a_page_that_becomes_a_fixed_box_around_a_layout_builder_scrolls_to_its_new_end() {
    const BEFORE: f64 = 500.0;
    const AFTER: f64 = 800.0;

    fn content(with_builder: bool) -> BoxedView {
        if with_builder {
            let builder =
                LayoutBuilder::new(|_ctx, _constraints: BoxConstraints| SizedBox::new(10.0, 10.0));
            SizedBox::new(WINDOW.width, AFTER).child(builder).boxed()
        } else {
            SizedBox::new(WINDOW.width, BEFORE).boxed()
        }
    }

    type Page = fn(ScrollController, BoxedView) -> BoxedView;
    let cases: [(&str, Page); 2] = [
        ("SingleChildScrollView", |controller, content| {
            SingleChildScrollView::new()
                .controller(controller)
                .child(content)
                .boxed()
        }),
        ("SliverToBoxAdapter", |controller, content| {
            CustomScrollView::new((SliverToBoxAdapter::new().child(content),))
                .controller(controller)
                .boxed()
        }),
    ];
    for (name, page) in cases {
        let controller = ScrollController::new();
        let view = |with_builder| {
            Constrain::tight(WINDOW).child(page(controller.clone(), content(with_builder)))
        };
        let end = || controller.position().extents_snapshot().max_scroll_extent;
        let mut t = Tester::mount(view(false));
        assert_eq!(end(), BEFORE - WINDOW.height, "{name}");

        t.replace_root(view(true));
        assert_eq!(end(), AFTER - WINDOW.height, "{name}: the new end");
        t.finish();
    }
}

/// A row that aligns on the baseline of a box of a fixed size takes part of its height from what
/// is in the box. While a `LayoutBuilder` there is not built, the scroll view around the row holds
/// its range back: a restored offset stays, and the range is out in the same frame, whether the
/// build moves the line or gives the box none.
#[test]
fn a_row_aligned_on_a_box_around_a_layout_builder_keeps_a_restored_offset() {
    /// The row's height with both boxes 100 long, and the line of the second 80 lower.
    const APART: f64 = 180.0;
    const ABOVE: f64 = 500.0;

    fn row(first: BoxedView) -> BoxedView {
        let second = Padding::new(EdgeInsets::new(80.0, 0.0, 0.0, 0.0)).child(Text::new("Low"));
        let boxed = |child: BoxedView| SizedBox::new(50.0, 100.0).child(child).boxed();
        Row::new(vec![boxed(first), boxed(second.boxed())])
            .cross_axis_alignment(CrossAxisAlignment::Baseline)
            .text_baseline(TextBaseline::Alphabetic)
            .boxed()
    }

    type First = fn() -> BoxedView;
    let cases: [(&str, First, f64); 3] = [
        ("a text", || Text::new("High").boxed(), APART),
        (
            "a builder of a text",
            || LayoutBuilder::new(|_ctx, _: BoxConstraints| Text::new("High")).boxed(),
            APART,
        ),
        (
            "a builder of a box with no line",
            || LayoutBuilder::new(|_ctx, _: BoxConstraints| SizedBox::new(10.0, 10.0)).boxed(),
            100.0,
        ),
    ];
    for (name, first, height) in cases {
        let end = ABOVE + height - WINDOW.height;
        let controller = ScrollController::with_initial_scroll_offset(end);
        let page = |content: BoxedView| {
            Constrain::tight(WINDOW).child(
                SingleChildScrollView::new()
                    .controller(controller.clone())
                    .child(content),
            )
        };
        let content = Column::new(vec![
            SizedBox::new(WINDOW.width, ABOVE).boxed(),
            row(first()),
        ]);
        let t = Tester::mount(page(content.boxed()));
        let extents = controller.position().extents_snapshot();
        assert_eq!(extents.max_scroll_extent, end, "{name}: the end");
        assert_eq!(controller.pixels(), end, "{name}: the restored offset");
        t.finish();
    }
}

/// A page that comes to hold such a row can be scrolled to its new end in the same frame, also when
/// the build gives the box no line: the row is laid out again for the range it held back, though
/// nothing it reads has moved.
#[test]
fn a_page_that_becomes_a_row_aligned_on_a_builder_with_no_line_scrolls_to_its_new_end() {
    const BEFORE: f64 = 500.0;
    const AFTER: f64 = 800.0;

    let controller = ScrollController::new();
    let page = |content: BoxedView| {
        Constrain::tight(WINDOW).child(
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(content),
        )
    };
    let end = || controller.position().extents_snapshot().max_scroll_extent;
    let mut t = Tester::mount(page(SizedBox::new(WINDOW.width, BEFORE).boxed()));
    assert_eq!(end(), BEFORE - WINDOW.height);

    let builder = LayoutBuilder::new(|_ctx, _: BoxConstraints| SizedBox::new(10.0, 10.0));
    let row = Row::new(vec![SizedBox::new(50.0, AFTER).child(builder).boxed()])
        .cross_axis_alignment(CrossAxisAlignment::Baseline)
        .text_baseline(TextBaseline::Alphabetic);
    t.replace_root(page(row.boxed()));
    assert_eq!(end(), AFTER - WINDOW.height, "the new end");
    t.finish();
}
