//! `AnimatedList`, `AnimatedGrid` and `SliverAnimatedList`: the keyed diff
//! through mounted trees — what an exit paints, which element a returning
//! key gets, where moved items are mid-slide — read back from the laid-out
//! opacity and offsets of each row.

use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::common::{TICK_DUE, fill_opacity, in_window};
use flui_animation::{MotionOverride, MotionSpec, Stagger, StaggerOrigin, curves};
use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{IntoView, ViewState};
use flui_widgets::{AnimatedGrid, AnimatedList, ColoredBox, SizedBox, Text};
use flui_widgets::{Effects, Transition};

/// The fill of row `id`, which names it in what the window draws.
fn fill(id: u32) -> Color {
    Color::rgb(10 + u8::try_from(id).expect("a small id"), 200, 240)
}

/// Every row's height, and a grid tile's side.
const ROW: f64 = 40.0;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// How often each row's state was created and disposed, by id.
#[derive(Default)]
struct Lives {
    inits: RefCell<FxHashMap<u32, usize>>,
    disposes: RefCell<FxHashMap<u32, usize>>,
}

impl Lives {
    fn inits(&self, id: u32) -> usize {
        self.inits.borrow().get(&id).copied().unwrap_or(0)
    }

    fn disposes(&self, id: u32) -> usize {
        self.disposes.borrow().get(&id).copied().unwrap_or(0)
    }
}

/// A stateful row labelled `row{id}`, `extent` tall, counting its state's
/// lifetime.
#[derive(Clone, StatefulView)]
struct Row {
    id: u32,
    extent: f64,
    lives: Rc<Lives>,
}

struct RowState {
    id: u32,
    lives: Rc<Lives>,
}

impl StatefulView for Row {
    type State = RowState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> RowState {
        RowState {
            id: self.id,
            lives: Rc::clone(&self.lives),
        }
    }
}

impl ViewState<Row> for RowState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        *self.lives.inits.borrow_mut().entry(self.id).or_default() += 1;
    }

    fn build(&self, view: &Row, _ctx: &dyn BuildContext) -> impl IntoView {
        let text = Text::new(format!("row{}", self.id));
        SizedBox::new(ROW, view.extent).child(ColoredBox::new(fill(self.id)).child(text))
    }

    fn dispose(&mut self) {
        *self.lives.disposes.borrow_mut().entry(self.id).or_default() += 1;
    }
}

/// A linear 100 ms fade, so a sample's opacity is its elapsed share.
fn fade() -> Transition {
    Transition::fade().duration(ms(100)).curve(curves::LINEAR)
}

/// A linear 100 ms slide.
fn slide() -> MotionSpec {
    MotionSpec::default()
        .duration(ms(100))
        .curve(curves::LINEAR)
}

/// A list of `ids` in a 100 × `height` viewport.
struct Fixture {
    lives: Rc<Lives>,
    height: f64,
    placement: Option<MotionSpec>,
}

impl Fixture {
    fn new(height: f64) -> Self {
        Self {
            lives: Rc::default(),
            height,
            placement: Some(slide()),
        }
    }

    /// The list of `ids`, under the window's own `AnimationRegistry`.
    fn bare_list(&self, ids: &[u32]) -> impl IntoView {
        let lives = Rc::clone(&self.lives);
        AnimatedList::new(
            ids.to_vec(),
            |id| *id,
            move |id| Row {
                id: *id,
                extent: ROW,
                lives: Rc::clone(&lives),
            },
        )
        .item_extent_estimate(ROW)
        .transition(fade())
        .placement(self.placement.clone())
    }

    /// The list of `ids` in a window of the fixture's height.
    fn show(&self, ids: &[u32]) -> Tester {
        let list = self.bare_list(ids);
        let mut t = Tester::mount(Constrain::tight(Size::new(100.0, self.height)).child(list));
        t.pump_for(TICK_DUE);
        t
    }

    /// Replace the list a window of the fixture's height shows with the one of `ids`.
    fn replace(&self, t: &mut Tester, ids: &[u32]) {
        t.replace_root(Constrain::tight(Size::new(100.0, self.height)).child(self.bare_list(ids)));
    }
}

/// Where row `id` is painted, from the top of the window.
fn top(t: &mut Tester, id: u32) -> f64 {
    t.rect(&find::text(format!("row{id}"))).y
}

/// Whether row `id` is mounted.
fn mounted(t: &mut Tester, id: u32) -> bool {
    !t.find_all(&find::text(format!("row{id}")).all()).is_empty()
}

/// The opacity the window shows the fill of row `id` at, of everything above it.
fn opacity(t: &mut Tester, id: u32) -> f64 {
    fill_opacity(t, fill(id)).unwrap_or_else(|| panic!("row{id} is drawn"))
}

fn within(actual: f64, low: f64, high: f64, what: &str) {
    assert!(
        actual > low && actual < high,
        "{what}: expected strictly between {low} and {high}, got {actual}"
    );
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: expected {expected} ± {tolerance}, got {actual}"
    );
}

/// A removed item stays where it was and fades out; once its exit has run it
/// is gone, its state disposed, and the item after it slides up.
#[test]
pub(crate) fn a_removed_item_plays_its_exit_and_then_drops() {
    let fixture = Fixture::new(400.0);
    let mut t = fixture.show(&[1, 2, 3]);
    close(top(&mut t, 3), 2.0 * ROW, 1e-9, "row3 mounts third");

    fixture.replace(&mut t, &[1, 3]);
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(50));
    close(
        opacity(&mut t, 2),
        0.5,
        0.05,
        "the leaving row at half time",
    );
    close(top(&mut t, 2), ROW, 1e-9, "the leaving row holds its place");
    close(
        top(&mut t, 3),
        2.0 * ROW,
        1e-9,
        "the next row waits behind it",
    );
    assert_eq!(fixture.lives.disposes(2), 0, "still mounted mid-exit");

    t.pump_for(ms(60));
    assert!(!mounted(&mut t, 2), "the exit ran out: the row is gone");
    assert_eq!(fixture.lives.disposes(2), 1, "and its state disposed");
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(50));
    within(top(&mut t, 3), ROW, 2.0 * ROW, "the next row slides up");
    t.pump_for(ms(100));
    close(top(&mut t, 3), ROW, 1e-9, "and lands in the gap");
    assert_eq!(fixture.lives.inits(3), 1, "the next row kept its state");
    t.finish();
}

/// A key that comes back mid-exit, at another index, takes back its element
/// and turns back from the opacity its exit reached.
#[test]
pub(crate) fn a_key_returning_mid_exit_reclaims_its_element() {
    let fixture = Fixture::new(400.0);
    let mut t = fixture.show(&[1, 2, 3]);
    fixture.replace(&mut t, &[1, 3]);
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(50));
    let seam = opacity(&mut t, 2);
    within(seam, 0.4, 0.6, "half way out");

    fixture.replace(&mut t, &[2, 1, 3]);
    t.pump_for(Duration::ZERO);
    close(
        opacity(&mut t, 2),
        seam,
        1e-9,
        "the return starts at the seam",
    );
    t.pump_for(ms(20));
    let next = opacity(&mut t, 2);
    assert!(
        next > seam && next - seam < 0.3,
        "rising from the seam: {seam} -> {next}"
    );
    t.pump_for(ms(100));
    close(opacity(&mut t, 2), 1.0, 1e-9, "fully back");
    assert_eq!(
        fixture.lives.disposes(2),
        0,
        "the element was never disposed"
    );
    assert_eq!(fixture.lives.inits(2), 1, "nor created again");
    assert_eq!(fixture.lives.inits(1), 1, "row1 kept its own element");
    close(top(&mut t, 2), 0.0, 1e-9, "in its new place");
    t.finish();
}

/// Swapped items slide past each other: mid-slide both sit strictly between
/// their old and new places, and they land exactly. Without placement they
/// jump.
#[test]
pub(crate) fn swapped_items_slide_between_their_places() {
    for (placement, sliding) in [(Some(slide()), true), (None, false)] {
        let mut fixture = Fixture::new(400.0);
        fixture.placement = placement;
        let mut t = fixture.show(&[1, 2]);
        fixture.replace(&mut t, &[2, 1]);
        t.pump_for(ms(50));
        if sliding {
            within(top(&mut t, 1), 0.0, ROW, "row1 slides down");
            within(top(&mut t, 2), 0.0, ROW, "row2 slides up");
        } else {
            close(top(&mut t, 1), ROW, 1e-9, "row1 jumps");
            close(top(&mut t, 2), 0.0, 1e-9, "row2 jumps");
        }
        t.pump_for(ms(100));
        close(top(&mut t, 1), ROW, 1e-9, "row1 lands");
        close(top(&mut t, 2), 0.0, 1e-9, "row2 lands");
        assert_eq!(
            (fixture.lives.inits(1), fixture.lives.inits(2)),
            (1, 1),
            "moved rows keep their state"
        );
        t.finish();
    }
}

/// Two items with one key are a caller bug, named with the key.
#[test]
pub(crate) fn a_duplicate_key_panics_naming_it() {
    let failure = flui_foundation::panic::catch(|| {
        AnimatedList::new([7_u32, 3, 7], |id| *id, |_| SizedBox::new(1.0, 1.0))
    })
    .expect_err("a duplicate key must be refused");
    let message = failure.text().unwrap_or_default();
    assert!(
        message.starts_with("BUG:") && message.contains("key 7"),
        "the panic names the duplicate key: {message}"
    );
}

/// Only an item laid out before and after a change slides: one brought back
/// from beyond the cache band appears in its place, even though it was laid
/// out somewhere else long ago, while the items it displaced slide.
#[test]
pub(crate) fn an_item_entering_the_band_takes_its_place_without_sliding() {
    let fixture = Fixture::new(100.0);
    let order = |head: &[u32], tail: &[u32]| -> Vec<u32> {
        let mut ids = head.to_vec();
        ids.extend((0..59).filter(|id| !head.contains(id)));
        ids.extend(tail);
        ids
    };
    // Row 59 starts on screen, then leaves the band for the far end.
    let mut t = fixture.show(&order(&[59], &[]));
    close(top(&mut t, 59), 0.0, 1e-9, "row59 starts first");
    fixture.replace(&mut t, &order(&[], &[59]));
    t.pump_for(ms(200));
    assert!(!mounted(&mut t, 59), "row59 is far beyond the band");

    // It comes back second, from where nothing on screen saw it.
    fixture.replace(&mut t, &order(&[0, 59], &[]));
    t.pump_for(ms(50));
    close(top(&mut t, 59), ROW, 1e-9, "row59 appears at its place");
    within(
        top(&mut t, 1),
        ROW,
        2.0 * ROW,
        "row1, laid out before, slides",
    );
    t.finish();
}

/// Placement follows the roster, not every layout: an item that grows moves
/// the items after it at once.
#[test]
pub(crate) fn a_resized_item_moves_its_followers_at_once() {
    let lives = Rc::new(Lives::default());
    let list = |first: f64| {
        let lives = Rc::clone(&lives);
        Constrain::tight(Size::new(100.0, 400.0)).child(
            AnimatedList::new(
                [(1_u32, first), (2, ROW)],
                |row| row.0,
                move |row| Row {
                    id: row.0,
                    extent: row.1,
                    lives: Rc::clone(&lives),
                },
            )
            .item_extent_estimate(ROW)
            .transition(fade())
            .placement(Some(slide())),
        )
    };
    let mut t = Tester::mount(list(ROW));
    t.replace_root(list(1.5 * ROW));
    t.pump_for(ms(10));
    close(
        top(&mut t, 2),
        1.5 * ROW,
        1e-9,
        "row2 follows the resize at once",
    );
    t.finish();
}

/// Under reduced motion an insertion shows, a removal drops and a move lands
/// on the next frame; at full motion the same frame is mid-flight.
#[test]
pub(crate) fn reduced_motion_lands_every_change_on_the_next_frame() {
    for (policy, reduced) in [
        (MotionOverride::Full, false),
        (MotionOverride::Reduce, true),
    ] {
        let fixture = Fixture::new(400.0);
        let mut t = fixture.show(&[1, 2, 3]);
        t.platform().set_motion(policy);
        // 2 leaves, 4 enters, 1 and 3 swap.
        fixture.replace(&mut t, &[3, 4, 1]);
        t.pump_for(Duration::ZERO);
        t.pump_for(ms(10));
        let what = |case: &str| format!("{policy:?}: {case}");
        if reduced {
            assert!(!mounted(&mut t, 2), "{}", what("the removal dropped"));
            close(opacity(&mut t, 4), 1.0, 1e-9, &what("the insertion shows"));
            close(top(&mut t, 3), 0.0, 1e-9, &what("the move landed"));
        } else {
            assert!(mounted(&mut t, 2), "{}", what("the removal is leaving"));
            within(
                opacity(&mut t, 4),
                0.0,
                1.0,
                &what("the insertion is entering"),
            );
            within(top(&mut t, 3), 0.0, 2.0 * ROW, &what("the move is sliding"));
        }
        t.finish();
    }
}

/// A grid's tiles slide between cells across both axes.
#[test]
pub(crate) fn grid_tiles_slide_between_cells() {
    let lives = Rc::new(Lives::default());
    // Two 40 px columns: tiles are 40 × 40.
    let grid = |ids: &[u32]| {
        let lives = Rc::clone(&lives);
        Constrain::tight(Size::new(2.0 * ROW, 400.0)).child(
            AnimatedGrid::new(
                SliverGridDelegateWithFixedCrossAxisCount::new(2),
                ids.to_vec(),
                |id| *id,
                move |id| Row {
                    id: *id,
                    extent: ROW,
                    lives: Rc::clone(&lives),
                },
            )
            .transition(fade())
            .placement(Some(slide())),
        )
    };
    let mut t = Tester::mount(grid(&[1, 2, 3]));
    let at = |t: &mut Tester, id: u32| {
        let tile = t.rect(&find::text(format!("row{id}")));
        (tile.x, tile.y)
    };
    assert_eq!(at(&mut t, 3), (0.0, ROW), "tile 3 starts below tile 1");

    // Tile 3 moves to the first cell; 1 and 2 shift one cell along.
    t.replace_root(grid(&[3, 1, 2]));
    t.pump_for(ms(50));
    let three = at(&mut t, 3);
    within(three.1, 0.0, ROW, "tile 3 rises");
    close(three.0, 0.0, 1e-9, "in its column");
    let two = at(&mut t, 2);
    within(two.0, 0.0, ROW, "tile 2 crosses columns");
    within(two.1, 0.0, ROW, "and drops a row");
    t.pump_for(ms(100));
    assert_eq!(at(&mut t, 2), (0.0, ROW), "tile 2 lands in its new cell");
    t.finish();
}

/// The items a staggered list mounts with arrive one stagger step apart.
#[test]
pub(crate) fn a_staggered_list_mounts_its_items_one_after_another() {
    let lives = Rc::new(Lives::default());
    let entrance = Effects::new()
        .duration(ms(100))
        .curve(curves::LINEAR)
        .fade_in();
    let list = AnimatedList::new(
        [0_u32, 1, 2],
        |id| *id,
        move |id| Row {
            id: *id,
            extent: ROW,
            lives: Rc::clone(&lives),
        },
    )
    .item_extent_estimate(ROW)
    .stagger(entrance, Stagger::new(ms(100), StaggerOrigin::First));
    let mut t = in_window(SizedBox::shrink(), 100, 400);
    t.pump_for(TICK_DUE);
    t.replace_root(list);
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(150));
    close(opacity(&mut t, 0), 1.0, 1e-9, "the first arrived");
    close(opacity(&mut t, 1), 0.5, 0.05, "the second is half way");
    assert_eq!(
        fill_opacity(&mut t, fill(2)),
        None,
        "the third waits its turn"
    );
    t.finish();
}

/// An item whose destructor panics when its exit drops it: the failure
/// propagates once the roster is committed, and the list keeps working.
#[test]
pub(crate) fn a_panicking_item_drop_leaves_the_list_working() {
    struct Item {
        id: u32,
        armed: Rc<Cell<bool>>,
    }
    impl Drop for Item {
        fn drop(&mut self) {
            if self.armed.get() && self.id == 2 {
                self.armed.set(false);
                panic!("item 2 drop panics");
            }
        }
    }
    let lives = Rc::new(Lives::default());
    let armed = Rc::new(Cell::new(false));
    let list = |ids: &[u32]| {
        let lives = Rc::clone(&lives);
        let items: Vec<Item> = ids
            .iter()
            .map(|&id| Item {
                id,
                armed: Rc::clone(&armed),
            })
            .collect();
        AnimatedList::new(
            items,
            |item| item.id,
            move |item| Row {
                id: item.id,
                extent: ROW,
                lives: Rc::clone(&lives),
            },
        )
        .item_extent_estimate(ROW)
        .transition(fade())
        .placement(Some(slide()))
    };
    let mut t = in_window(list(&[1, 2, 3]), 100, 400);
    t.replace_root(list(&[1, 3]));
    armed.set(true);
    t.pump_for(Duration::ZERO);
    let outcome = flui_foundation::panic::catch(|| t.pump_for(ms(200)));
    assert!(!armed.get(), "the dropped item's destructor ran");
    drop(outcome);
    drop(t.take_destructor_panics());
    t.pump_for(ms(20));
    assert!(!mounted(&mut t, 2), "the dropped item stays dropped");

    t.replace_root(list(&[1, 3, 4]));
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(200));
    close(
        opacity(&mut t, 4),
        1.0,
        1e-9,
        "a later insertion still enters",
    );
    close(top(&mut t, 4), 2.0 * ROW, 1e-9, "after the survivors");
    t.finish();
}

/// Mounting a 5 000-item resting `AnimatedList` registers only the shared
/// placement clock + visible mounted rows (no per-item `DrivenController`,
/// `CurvedAnimation`, status `Subscription` or off-screen `PlacementSlot`).
#[test]
pub(crate) fn mounting_a_large_resting_list_avoids_offscreen_controllers_and_slots() {
    use flui_testing::heap::HeapCounts;

    let mount_cost = |count: u32| -> HeapCounts {
        let ids: Vec<u32> = (0..count).collect();
        let fixture = Fixture::new(120.0);
        let (counts, mut t) = HeapCounts::during(|| fixture.show(&ids));
        // Verify removing a visible resting item still materializes its exit driver smoothly.
        let mut without_first = ids;
        without_first.remove(0);
        fixture.replace(&mut t, &without_first);
        t.pump_for(Duration::ZERO);
        t.pump_for(ms(50));
        within(
            opacity(&mut t, 0),
            0.2,
            0.8,
            "resting item fades out on leave",
        );
        t.finish();
        counts
    };

    let small = mount_cost(100);
    let large = mount_cost(5_000);
    // 4 900 extra resting items need only their `Items` + `Entry` + `RosterSnapshot`
    // entries (~4 allocations per item: Rc<T>, Rc<BuilderEntry>, plus Vec/HashMap growth),
    // far below the ~11+ allocations per item that eager DrivenController + CurvedAnimation +
    // PlacementSlot + Subscription + dismissed Cell previously took (> 55 000 extra allocs).
    let extra_allocs = large.allocations.saturating_sub(small.allocations);
    assert!(
        extra_allocs < 16_000,
        "resting off-screen items must not materialize controllers or slots: 100={small:?}, 5000={large:?} (extra={extra_allocs})"
    );
}
