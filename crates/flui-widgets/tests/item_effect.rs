//! `.item_effect(..)` of the lists and grids: every one of them shows its rows through the effect,
//! and scrolling builds nothing for it (ADR-0544 §5).

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_objects::{ItemExtentDelegate, ItemExtentDimensions};
use flui_painting::styling::Color;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    ColoredBox, CustomScrollView, GridView, ItemAppearance, ItemEffect, ItemProgress, ListView,
    ScrollController, ScrollView, SizedBox, SliverFixedExtentList, SliverGrid, SliverList,
    SliverVariedExtentList,
};

const VIEW: f64 = 200.0;
const ITEM: f64 = 40.0;
const COUNT: usize = 50;
const ROW: Color = Color::rgb(10, 20, 30);

/// Shrinks a row to its place in the viewport: whole at the top, nothing of it at the bottom.
#[derive(Debug)]
struct Recede;

impl ItemEffect for Recede {
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance {
        let scale = 1.0 - progress.leading;
        ItemAppearance::default().with_transform(Matrix4::scaling(scale, scale, 1.0))
    }

    fn should_relayout(&self, _old: &dyn ItemEffect) -> bool {
        false
    }
}

/// [`ITEM`] for every row.
#[derive(Debug)]
struct Even;

impl ItemExtentDelegate for Even {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        ITEM
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// The rows built so far.
type Built = Rc<Cell<usize>>;

fn rows(built: &Built) -> impl Fn(usize) -> Option<BoxedView> + 'static {
    let built = Rc::clone(built);
    move |index| {
        (index < COUNT).then(|| {
            built.set(built.get() + 1);
            row()
        })
    }
}

fn row() -> BoxedView {
    SizedBox::new(VIEW, ITEM)
        .child(ColoredBox::new(ROW))
        .boxed()
}

/// The height of each row the last frame drew, from the top.
fn heights(t: &mut Tester) -> Vec<f64> {
    let mut rects = t.frame().draw_list().rects_of(ROW);
    rects.sort_by(|a, b| a.center().y.total_cmp(&b.center().y));
    rects.iter().map(Rect::height).collect()
}

/// Scrolls the view 10 px by its controller and gives the heights of its rows before and after.
/// `built` counts the rows of a view that builds its own.
fn scrolled(case: &str, view: &dyn Fn(ScrollController, &Built) -> BoxedView) {
    let (controller, built) = (ScrollController::new(), Built::default());
    let mut t = Tester::mount(
        Constrain::tight(Size::new(VIEW, VIEW)).child(view(controller.clone(), &built)),
    );
    let near = |seen: &[f64], expected: &[f64]| {
        assert!(
            seen.iter()
                .zip(expected)
                .all(|(seen, expected)| (seen - expected).abs() < 1e-6)
                && seen.len() >= expected.len(),
            "{case}: {seen:?}, not {expected:?}"
        );
    };
    // A row that starts at `y` of 200 is `1 - y / 200` of its 40 px.
    near(&heights(&mut t), &[40.0, 32.0, 24.0, 16.0, 8.0]);
    let mounted = built.replace(0);
    controller.jump_to(10.0).expect("no build runs");
    t.pump();
    near(&heights(&mut t), &[42.0, 34.0, 26.0, 18.0, 10.0]);
    assert_eq!(built.get(), 0, "{case}: {mounted} rows were built at first");
    t.finish();
}

#[test]
fn scrolling_a_list_with_an_item_effect_rebuilds_nothing() {
    let one_column =
        || SliverGridDelegateWithFixedCrossAxisCount::new(1).with_main_axis_extent(ITEM);
    let in_view = |controller: ScrollController, sliver: BoxedView| {
        CustomScrollView::new((sliver,))
            .controller(controller)
            .boxed()
    };
    scrolled("ListView::builder", &|controller, built| {
        ListView::builder(COUNT, ITEM, rows(built))
            .item_effect(Recede)
            .controller(controller)
            .boxed()
    });
    scrolled("ListView::varied_extent", &|controller, built| {
        ListView::varied_extent(COUNT, Even, rows(built))
            .item_effect(Recede)
            .controller(controller)
            .boxed()
    });
    scrolled("ListView::new", &|controller, _| {
        ListView::new(ITEM, (0..COUNT).map(|_| row()).collect::<Vec<_>>())
            .item_effect(Recede)
            .controller(controller)
            .boxed()
    });
    scrolled("GridView::builder", &|controller, built| {
        GridView::builder(one_column(), COUNT, rows(built))
            .item_effect(Recede)
            .controller(controller)
            .boxed()
    });
    scrolled("SliverList", &|controller, built| {
        let rows = SliverList::new(COUNT, ITEM, Rc::new(rows(built)));
        in_view(controller, rows.item_effect(Recede).boxed())
    });
    scrolled("SliverGrid", &|controller, built| {
        let tiles = SliverGrid::new(one_column(), COUNT, Rc::new(rows(built)));
        in_view(controller, tiles.item_effect(Recede).boxed())
    });
    scrolled("SliverFixedExtentList", &|controller, built| {
        let rows = SliverFixedExtentList::builder(ITEM, COUNT, rows(built));
        in_view(controller, rows.item_effect(Recede).boxed())
    });
    scrolled("SliverVariedExtentList", &|controller, built| {
        let rows = SliverVariedExtentList::builder(COUNT, Even, rows(built));
        in_view(controller, rows.item_effect(Recede).boxed())
    });
}
