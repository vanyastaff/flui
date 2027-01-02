//! Children of a tuple that come, go and change in number, and the state of their siblings
//! (ADR-0650).

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use crate::common::pager_alternatives;
use flui_foundation::ValueKey;
use flui_testing::scenario::{Tester, find, matcher::exists, matcher::gone};
use flui_widgets::prelude::*;
use flui_widgets::{IndexedStack, ListView, PageView, Wrap};

/// A button that counts its presses: `name 0`, then `name 1`.
#[component]
fn Tile(
    ctx: &dyn BuildContext,
    name: &'static str,
    #[state(ctx.signal(0))] presses: Signal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("{name} {}", presses.get(ctx))))
        .on_pressed(move |ctx| presses.update(ctx, |n| *n += 1))
}

/// A [`Tile`] with a key.
#[component]
fn KeyedTile(name: &'static str, #[view(key)] key: ValueKey<&'static str>) -> impl IntoView {
    let _ = key;
    Tile { name }
}

fn keyed(name: &'static str) -> KeyedTile {
    KeyedTile {
        name,
        key: ValueKey::new(name),
    }
}

/// `page` at step 0, and at the next one for each press of `next`.
#[component]
fn Steps(
    ctx: &dyn BuildContext,
    page: fn(u32) -> BoxedView,
    #[state(ctx.signal(0))] step: Signal<u32>,
) -> impl IntoView {
    Column::new((
        RawButton::new(Text::new("next")).on_pressed(move |ctx| step.update(ctx, |n| *n += 1)),
        page(step.get(ctx)),
    ))
    .main_axis_size(MainAxisSize::Min)
}

fn tile(name: &'static str) -> Tile {
    Tile { name }
}

/// Mounts `page` and presses each tile of `pressed` once.
fn steps(page: fn(u32) -> BoxedView, pressed: &[&str]) -> Tester {
    let mut t = Tester::mount(Steps { page });
    for name in pressed {
        t.tap(&find::button(format!("{name} 0")));
    }
    t
}

fn expect_shown(t: &mut Tester, shown: &[&str]) {
    for text in shown {
        t.expect(&find::text(*text), exists());
    }
}

#[test]
fn a_child_keeps_its_state_while_others_come_and_go() {
    let mut t = steps(
        |step| {
            let odd = step % 2 == 1;
            Column::new((
                odd.then(|| tile("before")),
                tile("between"),
                (!odd).then(|| tile("after")),
                tile("last"),
            ))
            .main_axis_size(MainAxisSize::Min)
            .boxed()
        },
        &["between", "after", "last"],
    );

    t.tap(&find::button("next"));
    expect_shown(&mut t, &["before 0", "between 1", "last 1"]);
    t.expect(&find::text("after 1"), gone());

    t.tap(&find::button("next"));
    expect_shown(&mut t, &["between 1", "after 0", "last 1"]);
    t.expect(&find::text("before 0"), gone());
    t.finish();
}

#[test]
fn a_child_keeps_its_state_between_two_that_change_their_type() {
    let mut t = steps(
        |step| {
            let side = || {
                if step == 0 {
                    Text::new("side").boxed()
                } else {
                    tile("side").boxed()
                }
            };
            Column::new((side(), tile("middle"), side()))
                .main_axis_size(MainAxisSize::Min)
                .boxed()
        },
        &["middle"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["middle 1"]);
    t.finish();
}

#[test]
fn a_list_among_children_grows_without_taking_the_state_of_the_next() {
    let mut t = steps(
        |step| {
            let rows = &["a", "b", "c"][..1 + step as usize];
            Column::new((
                rows.iter().map(|name| tile(name)).collect::<Vec<_>>(),
                tile("foot"),
                [tile("x"), tile("y")],
            ))
            .main_axis_size(MainAxisSize::Min)
            .boxed()
        },
        &["a", "foot", "y"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["a 1", "b 0", "foot 1", "x 0", "y 1"]);
    t.finish();
}

#[test]
fn an_item_with_a_key_moves_to_another_list_with_its_state() {
    let mut t = steps(
        |step| {
            let (open, done): (Vec<_>, Vec<_>) = ["a", "b", "c"]
                .iter()
                .partition(|name| step == 0 || **name != "b");
            let keyed = |names: Vec<&'static str>| names.into_iter().map(keyed).collect::<Vec<_>>();
            Column::new((keyed(open), Text::new("done"), keyed(done)))
                .main_axis_size(MainAxisSize::Min)
                .boxed()
        },
        &["b"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["a 0", "b 1", "c 0"]);
    let heading = t.rect(&find::text("done")).y;
    assert!(t.rect(&find::text("b 1")).y > heading);
    t.finish();
}

#[test]
fn an_absent_child_takes_no_index_and_no_gap() {
    let mut t = steps(
        |step| {
            let shown = IndexedStack::new((
                (step == 0).then(|| tile("first")),
                tile("second"),
                (step == 1).then(|| tile("third")),
            ))
            .index(Some(1 - step as usize));
            let row = Row::new((Text::new("l"), None::<Text>, Text::new("r"))).spacing(10.0);
            Column::new((shown, row))
                .main_axis_size(MainAxisSize::Min)
                .boxed()
        },
        &["second"],
    );
    let left = t.rect(&find::text("l"));
    let gap = t.rect(&find::text("r")).x - (left.x + left.width);
    assert!((gap - 10.0).abs() < 0.01, "one gap, not two: {gap:?}");

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["second 1"]);
    t.finish();
}

#[test]
fn a_wrapped_child_keeps_its_state_when_one_before_it_goes() {
    let mut t = steps(
        |step| {
            Wrap::new((
                (step == 0).then(|| tile("first")),
                tile("second"),
                (step == 1).then(|| tile("third")),
            ))
            .max_runs(NonZeroUsize::new(2).expect("two is not zero"))
            .boxed()
        },
        &["second"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["second 1", "third 0"]);
    t.finish();
}

#[test]
fn a_list_view_counts_the_rows_that_are_there() {
    let mut t = steps(
        |step| {
            let list = ListView::new(
                20.0,
                (
                    (step == 1).then(|| Text::new("note")),
                    vec![Text::new("row 1"), Text::new("row 2")],
                ),
            );
            SizedBox::new(200.0, 100.0).child(list).boxed()
        },
        &[],
    );
    let first = t.rect(&find::text("row 1")).y;

    t.tap(&find::button("next"));

    let moved = t.rect(&find::text("row 1")).y - first;
    assert!((moved - 20.0).abs() < 0.01, "{moved:?}");
    expect_shown(&mut t, &["note", "row 2"]);
    t.finish();
}

#[test]
fn a_page_keeps_its_state_when_one_before_it_goes() {
    let mut t = steps(
        |step| {
            let pages = PageView::new(
                pager_alternatives(),
                (
                    (step == 1).then(|| tile("other")),
                    tile("page"),
                    (step == 0).then(|| tile("next one")),
                ),
            );
            SizedBox::new(200.0, 100.0).child(pages).boxed()
        },
        &["page"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["page 1"]);
    t.finish();
}

#[test]
fn an_only_child_keeps_its_state_when_one_comes_before_it() {
    let mut t = steps(
        |step| {
            Column::new(((step == 1).then(|| tile("before")), tile("only")))
                .main_axis_size(MainAxisSize::Min)
                .boxed()
        },
        &["only"],
    );

    t.tap(&find::button("next"));

    expect_shown(&mut t, &["before 0", "only 1"]);
    t.finish();
}

/// Which children [`varied`] has at `step`: an optional one, a list, an optional one, a list.
fn lengths(step: u32) -> [usize; 4] {
    let mixed = (u64::from(step) + 7).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 20;
    let below = |shift: u32, bound: u64| ((mixed >> shift) % bound) as usize;
    [below(0, 2), below(5, 4), below(13, 2), below(19, 4)]
}

/// The names of the children of [`varied`], by the place each list and option has.
const VARIED: [&[&str]; 4] = [&["a"], &["b0", "b1", "b2"], &["c"], &["d0", "d1", "d2"]];

fn varied(step: u32) -> BoxedView {
    let [first, list, second, tail] = lengths(step);
    let run = |place: usize, length: usize| {
        VARIED[place][..length]
            .iter()
            .map(|name| tile(name))
            .collect::<Vec<_>>()
    };
    Column::new((
        (first == 1).then(|| tile("a")),
        run(1, list),
        tile("always"),
        (second == 1).then(|| tile("c")),
        run(3, tail),
    ))
    .main_axis_size(MainAxisSize::Min)
    .boxed()
}

#[test]
fn each_child_keeps_its_own_state_over_any_change_of_the_others() {
    let mut t = steps(varied, &[]);
    let mut presses = BTreeMap::from([("always", 0)]);
    for step in 0..24 {
        let mut now = BTreeMap::from([("always", presses["always"])]);
        for (names, length) in VARIED.iter().zip(lengths(step)) {
            for name in &names[..length] {
                now.insert(name, presses.get(name).copied().unwrap_or(0));
            }
        }
        presses = now;
        for (name, count) in &presses {
            t.expect(&find::text(format!("{name} {count}")), exists());
        }
        let pressed = *presses
            .keys()
            .nth(step as usize % presses.len())
            .expect("a child is always there");
        let count = presses.get_mut(pressed).expect("it is one of them");
        t.tap(&find::button(format!("{pressed} {count}")));
        *count += 1;
        t.tap(&find::button("next"));
    }
    t.finish();
}
