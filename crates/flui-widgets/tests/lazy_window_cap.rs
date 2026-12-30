//! A lazy window larger than what its host builds in one service: it fills over the passes of its
//! frame, and over the frames after it, and each frame draws what it has.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use flui_testing::scenario::Tester;
use flui_view::element::ElementKind;
use flui_view::{RenderObjectContext, RenderView, View, ViewExt};
use flui_widgets::prelude::*;

/// What a tile did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Built,
    LaidOut,
}

type Log = Rc<RefCell<Vec<Step>>>;

const TILE: Color = Color::rgb(10, 20, 30);

/// The tiles in a row; the window is 800 wide, so a tile is 8 by 8 and 60 rows of tiles take 480
/// of its 600 pixels.
const COLUMNS: usize = 125;

/// A box that fills its cell with [`TILE`] and logs its layouts.
#[derive(Clone)]
struct Tile {
    log: Log,
}

struct TileBox {
    log: Log,
}

impl std::fmt::Debug for TileBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TileBox")
    }
}

impl Inspect for TileBox {
    fn kind(&self) -> &'static str {
        "TileBox"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for TileBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.log.borrow_mut().push(Step::LaidOut);
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let rect = Rect::from_ltwh(0.0, 0.0, ctx.size().width, ctx.size().height);
        ctx.canvas().draw_rect(rect, &Paint::fill(TILE));
    }
}

impl RenderView for Tile {
    type Protocol = BoxProtocol;
    type RenderObject = TileBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> TileBox {
        TileBox {
            log: Rc::clone(&self.log),
        }
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut TileBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Tile {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A grid of `count` tiles that takes the height of all of them.
fn grid(count: usize, log: &Log) -> impl IntoView {
    let tile = Tile {
        log: Rc::clone(log),
    };
    SingleChildScrollView::new().child(
        GridView::builder(
            flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount::new(COLUMNS),
            count,
            move |index| {
                (index < count).then(|| {
                    tile.log.borrow_mut().push(Step::Built);
                    tile.clone().boxed()
                })
            },
        )
        .shrink_wrap(true)
        .repaint_boundaries(false),
    )
}

/// The tiles each service of the log built: a layout pass lays out what the service before it
/// built, so the builds between two layouts are one service's.
fn builds_of_services(log: &Log) -> Vec<usize> {
    log.take()
        .chunk_by(|before, after| before == after)
        .filter(|run| run[0] == Step::Built)
        .map(<[Step]>::len)
        .collect()
}

/// Where the last frame drew a tile, in order; no place is drawn twice.
fn drawn(t: &mut Tester) -> Vec<(i64, i64)> {
    let mut places: Vec<_> = t
        .frame()
        .draw_list()
        .rects_of(TILE)
        .into_iter()
        .map(|rect| {
            (
                (rect.top() * 10.0).round() as i64,
                (rect.left() * 10.0).round() as i64,
            )
        })
        .collect();
    places.sort_unstable();
    assert!(places.is_sorted_by(|a, b| a < b), "two tiles at one place");
    places
}

/// A service builds at most a thousand tiles, a frame has six passes for its services, and the
/// tiles of every one of them are in the frame: no tile a frame drew is missing from the next.
#[test]
fn a_window_past_the_cap_fills_with_every_resident_laid_out() {
    let log = Log::default();
    let mut t = Tester::mount(SizedBox::shrink());
    t.replace_root(grid(2_500, &log));
    assert_eq!(builds_of_services(&log), [1_000, 1_000, 500]);
    assert_eq!(drawn(&mut t).len(), 2_500, "full in its first frame");
    t.finish();
    log.take();

    let mut t = Tester::mount(SizedBox::shrink());
    t.replace_root(grid(7_000, &log));
    assert_eq!(
        builds_of_services(&log),
        [1_000; 7],
        "six in the frame, and one after it for the next"
    );
    let first = drawn(&mut t);
    assert_eq!(first.len(), 6_000);
    t.pump();
    assert_eq!(builds_of_services(&log), [0; 0], "nothing is built twice");
    let second = drawn(&mut t);
    assert_eq!(second.len(), 7_000);
    assert_eq!(second[..first.len()], first[..], "every tile stays drawn");
    t.finish();
}
