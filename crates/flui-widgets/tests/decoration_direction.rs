//! A decoration that follows the text direction (ADR-0579 §4): each widget that takes one draws in
//! right-to-left text the mirror of what it draws in left-to-right text, hears of a change of the
//! direction by itself, and one with physical sides does not.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::TextDirection::{self, Ltr, Rtl};
use flui_foundation::geometry::{Radius, Size};
use flui_objects::TrackSize;
use flui_painting::paint::Image;
use flui_painting::styling::{
    Border, BorderDirectional, BorderRadius, BorderRadiusDirectional, BorderSide, BorderStyle,
    BoxDecoration, Color, DecorationGeometry, DecorationImage, LinearGradient, Logical,
};
use flui_painting::{Alignment, AlignmentDirectional};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_view::{BoxedView, IntoView, ViewExt};
use flui_widgets::{
    Container, CustomScrollView, DecoratedBox, DecoratedSliver, Directionality, RowExtent,
    SizedBox, SliverTable, SliverToBoxAdapter, Table, TableRow,
};

const BOX: Size = Size::new(100.0, 40.0);
const RAMP: [Color; 2] = [Color::RED, Color::BLUE];

/// Puts a decoration on the box a widget draws.
type Taker = fn(DecorationGeometry) -> BoxedView;

/// The widgets that take a decoration of either frame.
fn takers() -> [(&'static str, Taker); 5] {
    [
        ("DecoratedBox", |decoration| {
            DecoratedBox::new(decoration).into_view().boxed()
        }),
        ("Container", |decoration| {
            Container::new().decoration(decoration).into_view().boxed()
        }),
        ("DecoratedSliver", |decoration| {
            let content = SliverToBoxAdapter::new().child(SizedBox::new(BOX.width, BOX.height));
            let sliver = DecoratedSliver::new(decoration).child(content);
            CustomScrollView::new(vec![sliver.into_view().boxed()])
                .into_view()
                .boxed()
        }),
        ("TableRow", |decoration| {
            let cells = vec![SizedBox::new(BOX.width, BOX.height).into_view().boxed()];
            Table::new(vec![TableRow::new(cells).decoration(decoration)])
                .into_view()
                .boxed()
        }),
        ("a row of a SliverTable", |decoration| {
            let row = move |_| {
                let cells = vec![SizedBox::new(BOX.width, BOX.height).into_view().boxed()];
                TableRow::new(cells).decoration(decoration.clone())
            };
            let extent = RowExtent::fixed(BOX.height);
            let table = SliverTable::new([TrackSize::Flex(1.0)], extent, 1, row);
            CustomScrollView::new((table,)).into_view().boxed()
        }),
    ]
}

/// A decoration for each part that has a side, and the physical one it is in each direction.
fn parts() -> Vec<(
    &'static str,
    BoxDecoration<f64, Logical>,
    [BoxDecoration; 2],
)> {
    let rule = Some(BorderSide::new(Color::GREEN, 4.0, BorderStyle::Solid));
    let round = Radius::circular(12.0);
    let picture = Image::solid_color(4, 4, Color::RED);
    let empty = BoxDecoration::directional;
    let gradient =
        |begin, end| BoxDecoration::with_gradient(LinearGradient::new(begin, end, RAMP).into());
    let image = |alignment| {
        BoxDecoration::with_image(DecorationImage::new(picture.clone()).with_alignment(alignment))
    };
    let corners = |radius: BorderRadius| {
        BoxDecoration::with_color(Color::BLUE).set_border_radius(Some(radius))
    };
    let start = BorderRadiusDirectional {
        top_start: round,
        ..BorderRadiusDirectional::ZERO
    };
    vec![
        (
            "border",
            empty().border(BorderDirectional::new(rule, None, None, None)),
            [
                BoxDecoration::new().set_border(Some(Border::new(None, None, None, rule))),
                BoxDecoration::new().set_border(Some(Border::new(None, rule, None, None))),
            ],
        ),
        (
            "corners",
            empty().set_color(Some(Color::BLUE)).border_radius(start),
            [
                corners(BorderRadius {
                    top_left: round,
                    ..BorderRadius::default()
                }),
                corners(BorderRadius {
                    top_right: round,
                    ..BorderRadius::default()
                }),
            ],
        ),
        (
            "gradient",
            empty().gradient(LinearGradient::along_text(RAMP)),
            [
                gradient(Alignment::CENTER_LEFT, Alignment::CENTER_RIGHT),
                gradient(Alignment::CENTER_RIGHT, Alignment::CENTER_LEFT),
            ],
        ),
        (
            "image",
            empty().image(
                DecorationImage::new(picture.clone())
                    .with_alignment(AlignmentDirectional::BOTTOM_START),
            ),
            [
                image(Alignment::BOTTOM_LEFT),
                image(Alignment::BOTTOM_RIGHT),
            ],
        ),
    ]
}

fn page(direction: TextDirection, view: BoxedView) -> Constrain {
    Constrain::tight(BOX).child(Directionality::new(direction, view))
}

/// Every command the frame draws.
fn drawn(t: &mut Tester) -> Vec<String> {
    let list = t.frame().draw_list();
    list.iter().map(|command| format!("{command:?}")).collect()
}

#[test]
fn a_logical_decoration_is_drawn_from_the_side_the_text_starts_at() {
    for (widget, take) in takers() {
        for (part, logical, physical) in parts() {
            let mut sides = Vec::new();
            for (direction, physical) in [Ltr, Rtl].into_iter().zip(physical) {
                let mut t = Tester::mount(page(direction, take(physical.into())));
                let expected = drawn(&mut t);
                t.finish();
                let mut t = Tester::mount(page(direction, take(logical.clone().into())));
                assert_eq!(drawn(&mut t), expected, "{widget}, {part}, {direction:?}");
                t.finish();
                sides.push(expected);
            }
            assert_ne!(sides[0], sides[1], "{widget}, {part}: the two sides differ");
        }
    }
}

/// A page that counts its builds.
#[derive(Clone, StatelessView)]
struct Page {
    take: Taker,
    builds: Rc<Cell<usize>>,
}

impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.builds, &other.builds)
    }
}

impl StatelessView for Page {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        let rule = Some(BorderSide::new(Color::GREEN, 4.0, BorderStyle::Solid));
        let border = BorderDirectional::new(rule, None, None, None);
        (self.take)(BoxDecoration::directional().border(border).into())
    }
}

#[test]
fn a_change_of_direction_repaints_a_logical_decoration_and_builds_nothing_above_it() {
    for (widget, take) in takers() {
        let builds = Rc::new(Cell::new(0));
        let view = || {
            let builds = Rc::clone(&builds);
            Page { take, builds }.into_view().boxed()
        };
        let mut t = Tester::mount(page(Rtl, view()));
        let from_the_right = drawn(&mut t);
        t.finish();

        builds.set(0);
        let mut t = Tester::mount(page(Ltr, view()));
        assert_ne!(drawn(&mut t), from_the_right, "{widget}: before the change");
        t.replace_root(page(Rtl, view()));
        t.pump();
        assert_eq!(drawn(&mut t), from_the_right, "{widget}: after the change");
        assert_eq!(builds.get(), 1, "{widget}: the page is built once");
        t.finish();
    }
}

/// How many views under a `Directionality` hear of its change, for a box of `decoration`.
fn dependents(decoration: DecorationGeometry, take: Taker) -> usize {
    let view = Directionality::new(Ltr, take(decoration));
    let mut t = Tester::mount(Constrain::tight(BOX).child(view));
    let heard = t.frame().inherited_dependents::<Directionality>();
    t.finish();
    heard[0]
}

/// Only a decoration that follows the text makes its box hear of the direction. The scroll view
/// around a sliver hears of it by itself.
#[test]
fn a_box_of_a_physical_decoration_does_not_hear_of_the_direction() {
    let of_the_page = [
        ("DecoratedBox", 0),
        ("Container", 0),
        ("DecoratedSliver", 1),
    ];
    for ((widget, take), (name, around)) in takers().into_iter().zip(of_the_page) {
        assert_eq!(widget, name);
        let physical = BoxDecoration::with_color(Color::RED);
        assert_eq!(dependents(physical.into(), take), around, "{widget}");
        let logical = BoxDecoration::directional().set_color(Some(Color::RED));
        assert_eq!(dependents(logical.into(), take), around + 1, "{widget}");
    }
}
