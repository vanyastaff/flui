//! Criterion 4 of #538: a vertical layout must not take a `Directionality`
//! dependency it cannot use.
//!
//! `Directionality::maybe_of` REGISTERS an inherited dependency, so calling it
//! unconditionally makes every `Column` rebuild when the ambient direction
//! changes -- including a centred one whose layout cannot move. The reference
//! gates the lookup itself (`widgets/basic.dart`'s `Flex._needTextDirection`:
//! horizontal always; vertical only for `CrossAxisAlignment::Start`/`End`,
//! because those name a reading edge rather than a physical one).
//!
//! The oracle asks the dependency directly. A rebuild-counting version of this
//! test was written first and is NOT usable: changing an inherited value means
//! rebuilding the widget that provides it, which rebuilds the whole subtree
//! regardless of who depends on what, so it reports the same count for a
//! dependent and a non-dependent child. It looked convincing -- red exactly
//! like the defect -- and applying the fix did not turn it green.
//!
//! The scenario tester reads no element's dependents, so the tests that count
//! them stay on the `lay_out` harness until a frame read does; the rest run on
//! the scenario tester.

use crate::common::{boxes_under_fixture, lay_out, tight};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_objects::CrossAxisAlignment;
use flui_painting::{Alignment, AlignmentDirectional};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{Align, Column, Directionality, SizedBox, Stack, Viewport};

/// Dependents of the ambient `Directionality` for a `Column` with `cross`.
fn directionality_dependents(cross: CrossAxisAlignment) -> usize {
    let mut laid = lay_out(
        Directionality::new(
            TextDirection::Ltr,
            Column::new((SizedBox::square(10.0),)).cross_axis_alignment(cross),
        ),
        tight(200.0, 200.0),
    );
    laid.inherited_dependent_count::<Directionality>()
}

/// `Start` names a READING edge, so a direction change genuinely moves this
/// column's children. It must take the dependency.
///
/// This is the control that keeps its sibling honest: without it, a zero there
/// could mean the lookup is gated correctly OR that nothing ever registers.
#[test]
pub(crate) fn a_start_aligned_column_depends_on_directionality() {
    assert_eq!(
        directionality_dependents(CrossAxisAlignment::Start),
        1,
        "CrossAxisAlignment::Start resolves against the reading direction, so \
         the column must depend on Directionality"
    );
}

/// Dependents of the ambient `Directionality` for a render-object widget mounted
/// under it.
fn render_dependents(view: impl flui_view::View) -> usize {
    let mut laid = lay_out(
        Directionality::new(TextDirection::Ltr, view),
        tight(200.0, 200.0),
    );
    laid.inherited_dependent_count::<Directionality>()
}

/// An absolute alignment names physical edges, so `Align` must not register a
/// `Directionality` dependency; a directional one names a reading edge and must.
/// `Stack` always registers one — it resolves the reading direction for its
/// directional `Positioned` children's `start`/`end` edges, which it cannot see
/// statically.
#[test]
pub(crate) fn directional_geometry_registers_a_direction_dependency_only_when_directional() {
    let absolute_align =
        render_dependents(Align::new(Alignment::CENTER).child(SizedBox::square(10.0)));
    assert_eq!(
        absolute_align, 0,
        "an absolute alignment names physical edges: no Directionality dependency"
    );
    let directional_align = render_dependents(
        Align::new(AlignmentDirectional::TOP_START).child(SizedBox::square(10.0)),
    );
    assert_eq!(
        directional_align, 1,
        "a directional alignment names a reading edge"
    );

    let absolute_stack = render_dependents(Stack::new((SizedBox::square(10.0),)));
    assert_eq!(
        absolute_stack, 1,
        "Stack always resolves the reading direction for Positioned start/end"
    );
    let directional_stack = render_dependents(
        Stack::new((SizedBox::square(10.0),)).alignment(AlignmentDirectional::TOP_START),
    );
    assert_eq!(
        directional_stack, 1,
        "a directional Stack alignment names a reading edge"
    );
}

/// A vertical viewport lays its horizontal cross axis against the reading
/// direction, so it must depend on it; a horizontal one lays a fixed
/// top-to-bottom cross axis and must not.
#[test]
pub(crate) fn a_vertical_viewport_depends_on_directionality_but_a_horizontal_one_does_not() {
    let vertical = render_dependents(Viewport::new(
        flui_rendering::view::ScrollPosition::fixed(0.0),
        (SizedBox::square(10.0),),
    ));
    assert_eq!(
        vertical, 1,
        "a vertical viewport's cross axis is horizontal (reading)"
    );
    let horizontal = render_dependents(
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SizedBox::square(10.0),),
        )
        .axis_direction(AxisDirection::LeftToRight),
    );
    assert_eq!(
        horizontal, 0,
        "a horizontal viewport's cross axis is top-to-bottom"
    );
}

/// The two hooks that configure a render object.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hook {
    Create,
    Update,
}

/// What the hooks of a [`DirectionProbe`] read, one entry per call.
type DirectionLog = std::rc::Rc<std::cell::RefCell<Vec<(Hook, Option<TextDirection>)>>>;

/// A leaf `RenderView` whose hooks read the ambient `Directionality` through
/// `RenderObjectContext::depend_on`, log what they read, and panic on `Rtl`
/// while `fail` is set.
#[derive(Clone)]
struct DirectionProbe {
    log: DirectionLog,
    fail: std::rc::Rc<std::cell::Cell<bool>>,
}

impl DirectionProbe {
    fn read(&self, hook: Hook, ctx: &flui_view::RenderObjectContext<'_>) {
        let direction =
            ctx.depend_on::<Directionality, _>(|d| flui_view::InheritedView::data(d).direction());
        self.log.borrow_mut().push((hook, direction));
        assert!(
            !(self.fail.get() && direction == Some(TextDirection::Rtl)),
            "DirectionProbe refuses Rtl"
        );
    }
}

impl flui_view::RenderView for DirectionProbe {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = flui_objects::RenderSizedBox;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        self.read(Hook::Create, ctx);
        flui_objects::RenderSizedBox::new(Some(10.0), Some(10.0))
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        self.read(Hook::Update, ctx);
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl flui_view::View for DirectionProbe {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

fn probe() -> (
    DirectionProbe,
    DirectionLog,
    std::rc::Rc<std::cell::Cell<bool>>,
) {
    let log = DirectionLog::default();
    let fail = std::rc::Rc::new(std::cell::Cell::new(false));
    let probe = DirectionProbe {
        log: std::rc::Rc::clone(&log),
        fail: std::rc::Rc::clone(&fail),
    };
    (probe, log, fail)
}

/// One hook configures a render object, once, with the inherited data
/// resolved: the creation in its first build, with no update after it, and the
/// update when its parent hands it a new view. Neither reads the direction
/// without the tree (`None`, which a widget turns into `Ltr`) first.
#[test]
pub(crate) fn a_render_object_is_configured_once_with_its_inherited_data() {
    let (view, log, _fail) = probe();
    let mut t = Tester::mount(in_space(Directionality::new(
        TextDirection::Rtl,
        view.clone(),
    )));
    assert_eq!(
        *log.borrow(),
        [(Hook::Create, Some(TextDirection::Rtl))],
        "the first build creates the render object with the ambient direction"
    );

    log.borrow_mut().clear();
    t.replace_root(in_space(Directionality::new(TextDirection::Rtl, view)));
    assert_eq!(
        *log.borrow(),
        [(Hook::Update, Some(TextDirection::Rtl))],
        "a view swap runs update_render_object once, with the tree in reach"
    );
    t.finish();
}

/// `view` in the 200×200 space these tests lay out in.
fn in_space(view: impl flui_view::IntoView) -> Constrain {
    Constrain::tight(Size::new(200.0, 200.0)).child(view)
}

/// Whether the window shows an error view.
fn shows_an_error_view(t: &mut Tester) -> bool {
    !t.frame()
        .render_all::<flui_objects::RenderErrorBox>()
        .is_empty()
}

/// A render view whose `update_render_object` panics on a dependency rebuild is
/// replaced by the error view and the next frame
/// runs: the failing element is not requeued.
#[test]
pub(crate) fn a_render_update_panic_on_a_dependency_rebuild_shows_the_error_view() {
    use crate::media_query_fields::StaticChild;
    use flui_view::ViewExt;

    let (view, log, fail) = probe();
    let preserved = |view: &DirectionProbe| StaticChild {
        inner: view.clone().boxed(),
    };
    let mut t = Tester::mount(in_space(Directionality::new(
        TextDirection::Ltr,
        preserved(&view),
    )));
    assert!(!shows_an_error_view(&mut t));

    fail.set(true);
    t.replace_root(in_space(Directionality::new(
        TextDirection::Rtl,
        preserved(&view),
    )));
    assert_eq!(
        log.borrow().last(),
        Some(&(Hook::Update, Some(TextDirection::Rtl))),
        "the direction change reached the preserved probe as a dependency rebuild"
    );
    assert!(
        shows_an_error_view(&mut t),
        "the panicking render view is replaced by the error view"
    );

    fail.set(false);
    t.pump();
    t.replace_root(in_space(Directionality::new(TextDirection::Rtl, view)));
    assert!(
        !shows_an_error_view(&mut t),
        "the next frame mounts the fixed view in the error view's place"
    );
    assert_eq!(
        log.borrow().last(),
        Some(&(Hook::Create, Some(TextDirection::Rtl)))
    );
    t.finish();
}

/// Flipping the ambient direction above a preserved `Row`, `Align` and `Table` reaches
/// their render objects as a dependency rebuild: the same render objects (no
/// remount) lay their children out from the other edge.
#[test]
pub(crate) fn a_direction_flip_reconfigures_preserved_render_objects_in_place() {
    use crate::media_query_fields::StaticChild;
    use flui_view::ViewExt;
    use flui_widgets::{Row, Table, TableRow};

    let row = || StaticChild {
        inner: Row::new((SizedBox::new(50.0, 50.0), SizedBox::new(30.0, 50.0))).boxed(),
    };
    let align = || StaticChild {
        inner: Align::new(AlignmentDirectional::CENTER_START)
            .child(SizedBox::new(40.0, 40.0))
            .boxed(),
    };
    // Two columns of the default `Flex(1.0)`, so each is 100 wide.
    let table = || StaticChild {
        inner: Table::new(vec![TableRow::new(vec![
            SizedBox::new(50.0, 50.0).boxed(),
            SizedBox::new(30.0, 50.0).boxed(),
        ])])
        .boxed(),
    };

    // The render object a row lays out, read by its type.
    type Parent = fn(&mut Tester) -> flui_foundation::RenderId;
    let parent: [Parent; 3] = [
        |t| {
            t.frame()
                .only::<flui_rendering::layout::Mounted<flui_objects::RenderFlex>>()
                .expect("one row")
                .render
        },
        |t| {
            t.frame()
                .only::<Mounted<flui_objects::RenderAlign>>()
                .expect("one align")
                .render
        },
        |t| {
            t.frame()
                .only::<Mounted<flui_objects::RenderTable>>()
                .expect("one table")
                .render
        },
    ];
    // The first child's box comes first under the fixture's, in tree order.
    let first_child_x = |t: &mut Tester| boxes_under_fixture(t)[0].offset.dx;
    for ((name, view, ltr_x, rtl_x), parent) in [
        ("Row", row().boxed(), 0.0, 150.0),
        ("Align", align().boxed(), 0.0, 160.0),
        ("Table", table().boxed(), 0.0, 100.0),
    ]
    .into_iter()
    .zip(parent)
    {
        let mut t = Tester::mount(in_space(Directionality::new(
            TextDirection::Ltr,
            view.clone(),
        )));
        let object = parent(&mut t);
        assert_eq!(
            first_child_x(&mut t),
            ltr_x,
            "{name}: Ltr starts at the left"
        );

        t.replace_root(in_space(Directionality::new(
            TextDirection::Rtl,
            view.clone(),
        )));
        assert_eq!(
            parent(&mut t),
            object,
            "{name}: the render object is preserved, not remounted"
        );
        assert_eq!(
            first_child_x(&mut t),
            rtl_x,
            "{name}: Rtl starts at the right"
        );

        t.replace_root(in_space(Directionality::new(TextDirection::Ltr, view)));
        assert_eq!(parent(&mut t), object);
        assert_eq!(first_child_x(&mut t), ltr_x, "{name}: back to Ltr");
        t.finish();
    }
}

/// Each shifted box takes an `AlignmentGeometry`: a directional alignment
/// resolves against the ambient direction, `TOP_START` naming the top-left
/// corner in LTR and the top-right one in RTL, and only a directional one
/// takes a `Directionality` dependency. Built with no alignment, each keeps
/// its default and takes none.
#[test]
pub(crate) fn shifted_boxes_resolve_a_directional_alignment_against_the_ambient_direction() {
    use crate::common::{LaidOut, loose};
    use flui_foundation::geometry::{Matrix4, Size};
    use flui_objects::{RenderFittedBox, RenderTransform};
    use flui_painting::AlignmentGeometry;
    use flui_view::ViewExt;
    use flui_widgets::{
        FittedBox, FractionallySizedBox, OverflowBox, SizedOverflowBox, Transform, UnconstrainedBox,
    };

    // The alignment a render object of type `T` was configured with.
    fn configured<T: flui_rendering::RenderObject<flui_rendering::protocol::BoxProtocol>>(
        laid: &LaidOut,
        render_type: &str,
        alignment: impl Fn(&T) -> Option<Alignment>,
    ) -> Option<(f64, f64)> {
        let id = laid.find_by_render_type(render_type);
        laid.pipeline_owner().with(|owner| {
            let render = owner
                .render_tree()
                .get(id)
                .and_then(|node| node.as_box())
                .and_then(|node| node.render_object().downcast_ref::<T>())
                .expect("the shifted box is mounted");
            alignment(render).map(|alignment| (alignment.x, alignment.y))
        })
    }
    // Where a box placed its child.
    fn child_offset(laid: &LaidOut, render_type: &str) -> (f64, f64) {
        let id = laid.find_by_render_type(render_type);
        let offset = laid.offset(laid.only_child(id));
        (offset.dx, offset.dy)
    }

    // Each row builds the box with `alignment`, or with none at all.
    type Make = fn(Option<AlignmentGeometry>) -> BoxedView;
    type Read = fn(&LaidOut) -> Option<(f64, f64)>;
    type Reading = Option<(f64, f64)>;
    // A row: its name, the constraints it is laid out under, how to build it,
    // how to read it, and the readings in LTR, in RTL and with no alignment.
    // A layout box is read where it placed its child, under constraints that
    // make it 200 wide: tight for a box that would shrink to its child under
    // loose ones, loose for an overflow box, which takes its 200 slot itself.
    type Case = (
        &'static str,
        flui_rendering::constraints::BoxConstraints,
        Make,
        Read,
        (Reading, Reading, Reading),
    );
    let cases: [Case; 6] = [
        (
            "FittedBox",
            loose(200.0),
            |alignment| {
                let fitted = FittedBox::new().child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(fitted.clone(), |alignment| fitted.alignment(alignment))
                    .boxed()
            },
            |laid| {
                configured(laid, "RenderFittedBox", |r: &Mounted<RenderFittedBox>| {
                    Some(r.configuration().alignment())
                })
            },
            (Some((-1.0, -1.0)), Some((1.0, -1.0)), Some((0.0, 0.0))),
        ),
        (
            "FractionallySizedBox",
            tight(200.0, 200.0),
            |alignment| {
                let sized = FractionallySizedBox::new()
                    .width_factor(0.5)
                    .child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(sized.clone(), |alignment| sized.alignment(alignment))
                    .boxed()
            },
            |laid| Some(child_offset(laid, "RenderFractionallySizedBox")),
            // Under the tight 200×200 box the child is 100 wide and 200 tall.
            (Some((0.0, 0.0)), Some((100.0, 0.0)), Some((50.0, 0.0))),
        ),
        (
            "UnconstrainedBox",
            tight(200.0, 200.0),
            |alignment| {
                let unconstrained = UnconstrainedBox::new().child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(unconstrained.clone(), |alignment| {
                        unconstrained.alignment(alignment)
                    })
                    .boxed()
            },
            |laid| Some(child_offset(laid, "RenderConstraintsTransformBox")),
            (Some((0.0, 0.0)), Some((160.0, 0.0)), Some((80.0, 80.0))),
        ),
        (
            "Transform",
            loose(200.0),
            |alignment| {
                let transform = Transform::new(Matrix4::IDENTITY).child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(transform.clone(), |alignment| {
                        transform.alignment(alignment)
                    })
                    .boxed()
            },
            |laid| {
                configured(
                    laid,
                    "RenderTransform",
                    |node: &Mounted<RenderTransform>| node.configuration().alignment(),
                )
            },
            // `Transform::new` has no pivot alignment until one is set.
            (Some((-1.0, -1.0)), Some((1.0, -1.0)), None),
        ),
        (
            "OverflowBox",
            loose(200.0),
            |alignment| {
                let overflow = OverflowBox::new()
                    .min_width(40.0)
                    .max_width(40.0)
                    .child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(overflow.clone(), |alignment| overflow.alignment(alignment))
                    .boxed()
            },
            |laid| Some(child_offset(laid, "RenderConstrainedOverflowBox")),
            (Some((0.0, 0.0)), Some((160.0, 0.0)), Some((80.0, 80.0))),
        ),
        (
            "SizedOverflowBox",
            loose(200.0),
            |alignment| {
                let overflow =
                    SizedOverflowBox::new(Size::new(200.0, 200.0)).child(SizedBox::new(40.0, 40.0));
                alignment
                    .map_or(overflow.clone(), |alignment| overflow.alignment(alignment))
                    .boxed()
            },
            |laid| Some(child_offset(laid, "RenderSizedOverflowBox")),
            (Some((0.0, 0.0)), Some((160.0, 0.0)), Some((80.0, 80.0))),
        ),
    ];

    for (name, constraints, make, read, (ltr, rtl, default)) in cases {
        let directional = Some(AlignmentGeometry::from(AlignmentDirectional::TOP_START));
        let mut laid = lay_out(
            Directionality::new(TextDirection::Ltr, make(directional)),
            constraints,
        );
        assert_eq!(read(&laid), ltr, "{name}: start is the left edge in LTR");
        assert_eq!(
            laid.inherited_dependent_count::<Directionality>(),
            1,
            "{name}: a directional alignment depends on the direction"
        );
        laid.pump_widget(Directionality::new(TextDirection::Rtl, make(directional)));
        assert_eq!(read(&laid), rtl, "{name}: start is the right edge in RTL");

        for (alignment, expected, what) in [
            (
                Some(AlignmentGeometry::from(Alignment::TOP_LEFT)),
                ltr,
                "an absolute alignment",
            ),
            (None, default, "the default alignment"),
        ] {
            let mut laid = lay_out(
                Directionality::new(TextDirection::Rtl, make(alignment)),
                constraints,
            );
            assert_eq!(read(&laid), expected, "{name}: {what} stays put under RTL");
            assert_eq!(
                laid.inherited_dependent_count::<Directionality>(),
                0,
                "{name}: {what} takes no dependency"
            );
        }
    }
}

/// A direction flip that moves a `FittedBox`'s directional alignment moves the
/// child's published semantics with its pixels: the fitted transform places
/// both, so the flip moves the child's node from the left edge to the
/// right one.
#[test]
pub(crate) fn a_fitted_child_moved_by_a_direction_flip_moves_its_semantics() {
    use crate::media_query_fields::StaticChild;
    use flui_painting::BoxFit;
    use flui_view::ViewExt;
    use flui_widgets::{FittedBox, Semantics};

    let fitted = || {
        StaticChild {
            inner: FittedBox::new()
                .fit(BoxFit::None)
                .alignment(AlignmentDirectional::TOP_START)
                .child(
                    Semantics::new()
                        .label("fitted")
                        .child(SizedBox::new(40.0, 40.0)),
                )
                .boxed(),
        }
        .boxed()
    };
    let mut t = Tester::mount(in_space(Directionality::new(TextDirection::Ltr, fitted())));
    assert_eq!(
        t.rect(&find::text("fitted")).x,
        0.0,
        "LTR: the child's node is at the left edge"
    );

    t.replace_root(in_space(Directionality::new(TextDirection::Rtl, fitted())));
    assert_eq!(
        t.rect(&find::text("fitted")).x,
        160.0,
        "RTL: the child's node moved to the right edge"
    );
    t.finish();
}

/// A view that is equal to every other of its type, so that a rebuild above it stops at it and
/// what is under it changes by its own dependencies alone.
#[derive(Clone, StatelessView)]
struct Held(BoxedView);

impl PartialEq for Held {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl StatelessView for Held {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.clone()
    }
}

/// An image and a container placed from the side the text starts at draw in either direction what
/// an alignment of that side draws, and only such an alignment takes the dependency.
#[test]
pub(crate) fn an_image_and_a_container_align_by_the_direction() {
    use flui_painting::paint::Image as Pixels;
    use flui_painting::styling::Color;
    use flui_painting::{AlignmentGeometry, BoxFit, ImagePlacement};
    use flui_view::ViewExt;
    use flui_widgets::{ColoredBox, Container, Image};

    type Aligned = fn(AlignmentGeometry) -> BoxedView;
    let widgets: [(&str, Aligned); 3] = [
        ("Image::alignment", |alignment| {
            Image::from_image(Pixels::solid_color(10, 10, Color::RED))
                .alignment(alignment)
                .boxed()
        }),
        ("Image::placement", |alignment| {
            Image::from_image(Pixels::solid_color(10, 10, Color::RED))
                .placement(ImagePlacement::fitted(BoxFit::None, alignment))
                .boxed()
        }),
        ("Container::alignment", |alignment| {
            let child = SizedBox::square(10.0).child(ColoredBox::new(Color::RED));
            Container::new().alignment(alignment).child(child).boxed()
        }),
    ];
    let commands = |t: &mut Tester| -> Vec<String> {
        let list = t.frame().draw_list();
        let drawn: Vec<_> = list.iter().map(|command| format!("{command:?}")).collect();
        assert!(!drawn.is_empty(), "something is drawn");
        drawn
    };
    let drawn = |direction, view: BoxedView| {
        let page = Constrain::tight(Size::new(100.0, 40.0));
        let mut t = Tester::mount(page.child(Directionality::new(direction, view)));
        t.pump();
        commands(&mut t)
    };
    let start = || AlignmentDirectional::TOP_START.into();
    for (widget, aligned) in widgets {
        let left = drawn(TextDirection::Ltr, aligned(Alignment::TOP_LEFT.into()));
        let right = drawn(TextDirection::Rtl, aligned(Alignment::TOP_RIGHT.into()));
        assert_ne!(left, right, "{widget}: the two sides differ");
        assert_eq!(
            drawn(TextDirection::Ltr, aligned(start())),
            left,
            "{widget}"
        );
        assert_eq!(
            drawn(TextDirection::Rtl, aligned(start())),
            right,
            "{widget}"
        );

        // A mounted one moves with the direction by itself, under a view no rebuild passes.
        let page = |direction| {
            let page = Constrain::tight(Size::new(100.0, 40.0));
            page.child(Directionality::new(direction, Held(aligned(start()))))
        };
        let mut t = Tester::mount(page(TextDirection::Ltr));
        t.pump();
        t.replace_root(page(TextDirection::Rtl));
        t.pump();
        assert_eq!(
            commands(&mut t),
            right,
            "{widget}: after the direction changed"
        );

        let physical = render_dependents(aligned(Alignment::TOP_LEFT.into()));
        let logical = render_dependents(aligned(start()));
        assert_eq!(
            (physical, logical),
            (0, 1),
            "{widget}: who hears of the direction"
        );
    }
}
