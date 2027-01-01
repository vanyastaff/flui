//! What a node paints in a space that moved shows where it would without one, and what stands
//! still in the space is not painted again when the space moves on (ADR-0622).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Offset, Point, Rect, Size};
use flui_foundation::{Single, Variable};
use flui_layer::{ScrollTrack, StaysWithin, TrackTime, TransformTrack};
use flui_objects::RenderColoredBox;
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{FrameRun, Probe, TreeNode, box_node, update_render_object};
use flui_rendering::traits::RenderBox;

use crate::hidden_blocks::Column;
use crate::measured_children::{drawn, only_children};
use crate::own_moves::{AROUND, Reads, apart, run, shows};
use crate::paint_reach::{STRIPS, Stage, Strip, Strips, Window, strip_at};

/// A window that shows its children `scroll` further up, row `i` at `20 * i`, each at `pinned`
/// in its own space where that is set for it, between two lines of its own.
#[derive(Clone, Debug)]
pub(crate) struct Scrolls {
    pub(crate) scroll: f64,
    /// Whether the scroll is held by a moved space, or by the places of the children alone.
    pub(crate) in_a_space: bool,
    pub(crate) clip: Clip,
    pub(crate) pinned: Option<(usize, f64)>,
    /// Whether each child is painted in a space of its own.
    pub(crate) children_apart: bool,
    /// Where the raster side takes the scroll from here by itself.
    pub(crate) way: Option<ScrollTrack>,
}

impl Scrolls {
    pub(crate) const fn to(scroll: f64) -> Self {
        Self {
            scroll,
            in_a_space: true,
            clip: Clip::HardEdge,
            pinned: None,
            children_apart: false,
            way: None,
        }
    }
}

impl flui_foundation::inspect::Inspect for Scrolls {
    fn kind(&self) -> &'static str {
        "Scrolls"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Scrolls {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        for row in 0..ctx.child_count() {
            let _ = ctx.layout_child(row, BoxConstraints::loose(Size::new(100.0, 200.0)))?;
            #[expect(clippy::cast_precision_loss, reason = "a fixture of a few rows")]
            let top = match self.pinned {
                Some((pinned, top)) if pinned == row => top,
                _ => row as f64 * 20.0 - self.scroll,
            };
            ctx.position_child(row, Offset::new(0.0, top));
        }
        Ok(ctx.constrain(Size::new(100.0, 50.0)))
    }

    fn keeps_hits_at(&self, at: TrackTime) -> bool {
        self.way.as_ref().is_some_and(|way| way.strays_at(at))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let line = |ctx: &mut PaintContext<'_, Variable>, top: f64| {
            let line = Rect::from_ltwh(0.0, top, 100.0, 1.0);
            ctx.canvas().draw_rect(line, &Paint::fill(Color::GREEN));
        };
        let rows = |ctx: &mut PaintContext<'_, Variable>| {
            line(ctx, 3.0);
            for row in 0..ctx.child_count() {
                let is_pinned = self.pinned.is_some_and(|(pinned, _)| pinned == row);
                if self.children_apart || self.way.is_some() && is_pinned {
                    ctx.paint_child_in_own_space(row, StaysWithin::ALWAYS);
                } else {
                    ctx.paint_child(row);
                }
            }
            line(ctx, 7.0);
        };
        let by = Offset::new(0.0, if self.in_a_space { -self.scroll } else { 0.0 });
        let window = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.with_clip_rect(window, self.clip, |ctx| match &self.way {
            Some(way) => {
                let along = Offset::new(0.0, -1.0);
                let track = TransformTrack::scrolled(Arc::new(way.clone()), along);
                ctx.in_scrolled_space(by, Arc::new(track), rows);
            }
            None => ctx.in_moved_space(by, rows),
        });
        line(ctx, 9.0);
    }
}

fn scrolled(run: &mut FrameRun, scroll: f64) {
    let window = run.id("scrolls");
    run.advance_layout::<Scrolls>(window, |window| window.scroll = scroll);
}

/// The space shows in nothing but the layer it is, and so does one of a child's own in it: not in the
/// picture, the clips, the boxes and coordinates of the nodes, or in what a paint anchor above reads,
/// whether a node is painted with the frame or alone, and after the space moved on.
///
/// Red-check: leave the space out of what the anchor above two boundaries is read through, or out
/// of the place the node draws at itself.
/// ```diff
/// src/pipeline/owner/paint.rs
/// -            space: self.space + by,
/// +            space: self.space,
/// ```
/// ```diff
/// src/context/paint.rs
/// -        self.origin = stood - by;
/// ```
#[test]
fn a_moved_space_shows_what_stands_in_it_where_it_would_stand_without_it() {
    for (name, around) in AROUND {
        let mut runs = [(false, false), (true, false), (true, true)].map(|(in_a_space, apart)| {
            let reads = Reads::default();
            let window = Scrolls {
                in_a_space,
                children_apart: apart,
                ..Scrolls::to(5.0)
            };
            let window = box_node(window).label("scrolls");
            let leaf = box_node(reads.clone()).label("leaf");
            (run(around(window, leaf)), reads)
        });
        let layers = runs.each_ref().map(|(run, _)| {
            let layers = run.structure();
            let of_space = layers.iter().filter(|kind| kind.contains("Transform"));
            of_space.count()
        });
        assert_eq!(layers[..2], [0, 1], "{name}");
        assert!(layers[2] >= 1, "{name}");
        for to in [5.0, 2.0, 0.0, 9.0] {
            for (run, _) in &mut runs {
                scrolled(run, to);
            }
            let [plain, spaced, apart] = runs.each_ref().map(|(run, reads)| shows(run, reads));
            assert_eq!(plain, spaced, "{name}, at {to}");
            assert_eq!(plain, apart, "{name}, at {to}: in a space of its own");
            for (run, _) in &mut runs {
                let leaf = run.id("leaf");
                run.mark_needs_paint(leaf);
                let _ = run.pump();
            }
            let [plain, spaced, apart] = runs.each_ref().map(|(run, reads)| shows(run, reads));
            assert_eq!(plain, spaced, "{name}, at {to}: the leaf painted alone");
            assert_eq!(
                plain, apart,
                "{name}, at {to}: the leaf painted alone, in its own space"
            );
        }
    }
}

/// Mounts [`STRIPS`] strips in `window`, strip `i` in what `row` makes of it.
pub(crate) fn stage(window: Scrolls, row: impl Fn(TreeNode) -> TreeNode) -> Stage {
    let mut strips = Strips::default();
    let mut root = box_node(window).label("window");
    for _ in 0..STRIPS {
        root = root.child(row(strips.next()));
    }
    Stage::of(root, strips)
}

fn scroll(stage: &mut Stage, change: impl FnOnce(&mut Scrolls)) {
    update_render_object::<Scrolls>(&mut stage.owner, stage.window, |window| {
        change(window);
        RenderUpdateImpact::LAYOUT
    });
}

/// [`stage`] at a place no float holds, so that a sum with the place of a row is rounded.
pub(crate) fn stage_between(window: Scrolls, mut row: impl FnMut(TreeNode) -> TreeNode) -> Stage {
    let mut strips = Strips::default();
    let mut rows = box_node(window).label("window");
    for _ in 0..STRIPS {
        rows = rows.child(row(strips.next()));
    }
    let between = EdgeInsets::only_top(13.7);
    let root = box_node(Mounted::new(flui_objects::RenderPadding::new(between)));
    Stage::of(root.child(rows), strips)
}

/// How often each strip was painted by the frame that follows `change`.
pub(crate) fn paints_of(stage: &mut Stage, change: impl FnOnce(&mut Scrolls)) -> Vec<usize> {
    let before = stage.paints();
    scroll(stage, change);
    let _ = stage.frame();
    let paints = stage.paints();
    paints
        .iter()
        .zip(before)
        .map(|(now, was)| now - was)
        .collect()
}

/// A scroll paints the rows the window's edges cut and the ones that come in, and none of those
/// that only moved. The scene is the one a first paint at that scroll gives.
///
/// Red-check: hold a row's stretch to the very clip it was painted under.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -                || then.cull.shows_all(reached) && here.cull.shows_all(reached))
/// +                || false)
/// ```
#[test]
fn a_scroll_paints_only_the_rows_the_edges_cut() {
    let mut list = stage(Scrolls::to(0.0), |strip| strip);
    let _ = list.frame();
    for (to, painted) in [
        // The top cuts 0 now, and the bottom still cuts 2.
        (5.0, [1, 0, 1, 0, 0]),
        // 2 is whole now, and 3 comes in.
        (12.0, [1, 0, 1, 1, 0]),
        (25.0, [0, 1, 0, 1, 0]),
        (0.0, [1, 1, 1, 0, 0]),
    ] {
        assert_eq!(
            paints_of(&mut list, |window| window.scroll = to),
            painted,
            "to {to}"
        );
        let fresh = stage(Scrolls::to(to), |strip| strip).frame();
        assert_eq!(list.drawn(), fresh, "at {to}");
    }
}

/// A clip around the window hides it by where its rows show, not by where they stand in its space:
/// the rows show from 5 on, in a clip that ends at 50, and stand 55 below that.
///
/// Red-check: let the reach out of the space as it is inside.
/// ```diff
/// src/pipeline/owner/paint/reach.rs
/// -            Self::Moved(by) => inside.moved_by(by),
/// +            Self::Moved(_) => inside,
/// ```
#[test]
fn a_clip_around_the_window_sees_its_rows_where_they_show() {
    let nested = |in_a_space, around| {
        let mut strips = Strips::default();
        let mut window = box_node(Scrolls {
            in_a_space,
            clip: Clip::None,
            ..Scrolls::to(55.0)
        });
        for _ in 0..STRIPS {
            window = window.child(strips.next());
        }
        let beside = box_node(Scrolls::to(0.0));
        let root = box_node(Scrolls::to(around)).label("window");
        Stage::of(root.child(window).child(beside), strips)
    };
    let mut around = nested(true, -60.0);
    assert!(!around.frame().is_empty(), "rows show");
    for to in [-55.0, -60.0] {
        scroll(&mut around, |window| window.scroll = to);
        assert_eq!(around.frame(), nested(false, to).frame(), "at {to}");
    }
}

/// A place in the space comes back from a scroll of a part of a pixel within the rounding of two
/// large numbers, and that is the same place.
///
/// Red-check: hold a row to the very place it was painted at.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -    const ROUNDING: f64 = 1.0 / 1_048_576.0;
/// +    const ROUNDING: f64 = 0.0;
/// ```
#[test]
fn a_scroll_by_parts_of_a_pixel_paints_no_row_that_only_moved() {
    let mut list = stage_between(Scrolls::to(4.0), |strip| strip);
    list.owner
        .set_device_pixel_ratio(DevicePixelRatio::try_new(1.5).expect("a ratio"));
    let _ = list.frame();
    for step in 1..=12 {
        let to = 4.0 + f64::from(step) / 1.5 / 1.1;
        let painted = paints_of(&mut list, |window| window.scroll = to);
        assert_eq!(painted[1], 0, "the row that is whole, at {to}");
    }
}

/// A row in a repaint boundary keeps its place in the scene too, to the bit where the scroll is a
/// part of a pixel: the frame changes the one layer.
///
/// Red-check: tell the scene of the rounding.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -    const ROUNDING: f64 = 1.0 / 1_048_576.0;
/// +    const ROUNDING: f64 = 0.0;
/// ```
#[test]
fn a_scroll_moves_no_boundary_that_stands_in_the_space() {
    let mut list = stage_between(Scrolls::to(5.0), apart);
    let _ = list.frame();
    let stood = list.placements();
    assert_eq!(stood.len(), STRIPS, "each is near enough to be slotted");
    for step in 1..=12 {
        let to = 5.0 + f64::from(step) / 3.3;
        let painted = paints_of(&mut list, |window| window.scroll = to);
        assert_eq!(painted, [0; STRIPS], "at {to}");
        assert_eq!(list.placements(), stood, "at {to}");
        let fresh = stage_between(Scrolls::to(to), apart).frame();
        for (shown, fresh) in list.drawn().iter().zip(fresh) {
            assert!((shown.min.y - fresh.min.y).abs() < 1e-6, "at {to}");
        }
    }
}

/// A child that stands still in the window while the space moves under it is painted where the
/// window has it.
#[test]
fn a_pinned_child_stays_where_the_window_has_it() {
    for row in [|strip| strip, apart] {
        for children_apart in [false, true] {
            let pinned = |scroll| Scrolls {
                pinned: Some((4, 0.0)),
                children_apart,
                ..Scrolls::to(scroll)
            };
            let mut list = stage(pinned(3.0), row);
            let _ = list.frame();
            for to in [8.0, 21.0, 0.0] {
                scroll(&mut list, |window| window.scroll = to);
                let shown = list.frame();
                assert!(shown.contains(&strip_at(0, 0.0)), "at {to}: {shown:?}");
                assert_eq!(shown, stage(pinned(to), row).frame(), "at {to}");
            }
        }
    }
}

/// A child in a space of its own is painted once, wherever it goes next: it stands still in the
/// window while the rows scroll under it, and it slides. Only an edge of the window that cuts it has
/// it painted again.
///
/// Red-check: paint it in the space of the rows.
/// ```diff
/// src/pipeline/owner/paint.rs
/// -                let own_space = (spliced == SplicedAt::OwnSpace
/// +                let own_space = (spliced != SplicedAt::OwnSpace
/// ```
#[test]
fn a_child_in_a_space_of_its_own_is_painted_once_wherever_it_moves() {
    let mut list = stage_between(pinned_in_its_own(3.0, 5.0), |strip| strip);
    let _ = list.frame();
    for (to, place) in [(8.3, 5.0), (21.1, 5.0), (21.9, 9.0), (0.0, 15.0)] {
        let painted = paints_of(&mut list, |shown| *shown = pinned_in_its_own(to, place));
        assert_eq!(painted[4], 0, "at {to}, the child at {place}");
        let fresh = stage_between(pinned_in_its_own(to, place), |strip| strip).frame();
        assert_eq!(list.drawn().len(), fresh.len(), "at {to}");
        for (shown, fresh) in list.drawn().iter().zip(&fresh) {
            assert!((shown.min.y - fresh.min.y).abs() < 1e-6, "at {to}");
        }
    }
    let cut = paints_of(&mut list, |window| window.pinned = Some((4, 30.0)));
    assert_eq!(cut[4], 1, "cut by the edge of the window");
}

/// The last strip at `place` in the window, over rows scrolled by `scroll`, each in a space of its own.
fn pinned_in_its_own(scroll: f64, place: f64) -> Scrolls {
    Scrolls {
        pinned: Some((4, place)),
        children_apart: true,
        ..Scrolls::to(scroll)
    }
}

/// A child that stands still in the window is not walked for a boundary it slots, whose record names
/// its place in the window, nor for ink that has no bound, which the clip is asked about: both come
/// back within the rounding of the places that add up to them.
///
/// Red-check: hold either to the bits.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -            && (!named || stands_at(then.space, here.space) && then.anchor == here.anchor)
/// +            && (!named || then.space == here.space && then.anchor == here.anchor)
/// ```
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -            && (then.cull.stands_at(here.cull)
/// +            && (then.cull == here.cull
/// ```
#[test]
fn a_child_that_stands_still_in_the_window_is_not_walked_for_what_it_holds() {
    let walks = Rc::new(Cell::new(0));
    let mut row = 0;
    let mut list = stage_between(pinned_in_its_own(3.0, 5.1), |strip| {
        row += 1;
        let (walks, counted) = (walks.clone(), row == STRIPS);
        let slotted = apart(box_node(Reads::default()));
        let row = drawn(move |ctx| {
            walks.set(walks.get() + usize::from(counted));
            ctx.paint_children();
        });
        row.child(strip).child(slotted)
    });
    let mut unbounded = stage_between(pinned_in_its_own(3.0, 5.1), |strip| strip);
    let last = unbounded.strips[4];
    update_render_object::<Strip>(&mut unbounded.owner, last, |strip| {
        strip.flood = true;
        RenderUpdateImpact::PAINT
    });
    let (_, _) = (list.frame(), unbounded.frame());
    walks.set(0);
    for step in 1..=12 {
        let to = 3.0 + f64::from(step) / 3.3;
        let _ = paints_of(&mut list, |window| window.scroll = to);
        assert_eq!(walks.get(), 0, "it slots a boundary, at {to}");
        let painted = paints_of(&mut unbounded, |window| window.scroll = to);
        assert_eq!(painted[4], 0, "its ink has no bound, at {to}");
    }
}

/// A box that is the paint anchor of what it holds once it is told to be.
#[derive(Debug)]
struct TurnsAnchor(bool);

impl flui_foundation::inspect::Inspect for TurnsAnchor {
    fn kind(&self) -> &'static str {
        "TurnsAnchor"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for TurnsAnchor {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let child = ctx.layout_child(0, *ctx.constraints())?;
        ctx.position_child(0, Offset::ZERO);
        Ok(child)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn is_paint_anchor(&self) -> bool {
        self.0
    }
}

/// A row that slots a boundary beside what it draws is painted again where the space moved: the
/// boundary's record names the space, and an anchor that comes to stand above a window that is
/// clean is read through it.
///
/// Red-check: take the row over whatever it slots.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -        let named = slots || then.anchor.is_some() || here.anchor.is_some();
/// +        let named = then.anchor.is_some() || here.anchor.is_some();
/// ```
#[test]
fn a_boundary_inside_a_row_knows_the_space_it_stands_in_after_a_scroll() {
    let reads = Reads::default();
    let row = drawn(only_children).child(apart(box_node(reads.clone()).label("leaf")));
    let window = Scrolls {
        // Under a clip a boundary reaches so far around itself that its row is painted for that.
        clip: Clip::None,
        ..Scrolls::to(5.0)
    };
    let window = box_node(window)
        .label("scrolls")
        .child(row)
        .child(Strips::default().next());
    let mut run = run(box_node(TurnsAnchor(false))
        .label("anchor")
        .child(apart(window)));
    scrolled(&mut run, 8.0);
    let anchor = run.id("anchor");
    run.advance_paint::<TurnsAnchor>(anchor, |anchor| anchor.0 = true);
    let leaf = run.id("leaf");
    run.mark_needs_paint(leaf);
    let _ = run.pump();
    let read = reads.0.get().expect("an anchor stands above");
    assert_eq!(read.offset, Offset::new(0.0, -8.0));
}

/// A hidden row is measured as far as it reaches whichever space it paints its children in, so a
/// scroll that brings in one of them alone shows it.
///
/// Red-check: measure the child at the origin of its space.
/// ```diff
/// src/pipeline/owner/paint/measure.rs
/// -                    FragmentOp::ChildInOwnSpace(index, _) => (index..index + 1, None),
/// +                    FragmentOp::ChildInOwnSpace(index, _) => (index..index + 1, Some(Default::default())),
/// ```
#[test]
fn a_hidden_child_in_a_space_of_its_own_is_measured_where_it_would_show() {
    let rows = |apart: bool| {
        let mut stage = Stage::of_rows(Window::new(), |_| {
            let draw = move |ctx: &mut PaintContext<'_, Variable>| {
                for child in 0..ctx.child_count() {
                    if apart {
                        ctx.paint_child_in_own_space(child, StaysWithin::ALWAYS);
                    } else {
                        ctx.paint_child(child);
                    }
                }
            };
            let strip = || box_node(RenderColoredBox::red(100.0, 20.0));
            let row = box_node(Column::new(20.0, draw));
            row.child(strip()).child(strip())
        });
        let first = stage.frame();
        let measured = stage.owner.counters().nodes_measured;
        let shown = [110.0, 45.0, 90.0].map(|scroll| {
            stage.update_window(|window| window.scroll = scroll);
            stage.frame()
        });
        (first, measured, shown)
    };
    let (plain, apart) = (rows(false), rows(true));
    assert!(plain.1 > 0, "premise: a row is measured");
    assert_eq!(apart, plain);
    let last = &plain.2[0];
    assert_eq!(
        last.len(),
        1,
        "premise: the second strip of the last row alone"
    );
}
