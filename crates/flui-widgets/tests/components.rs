//! Views written as one function with `#[component]` (ADR-0649).

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::inspect::Inspect;
use flui_testing::scenario::{Tester, find, matcher::exists, matcher::gone};
use flui_widgets::prelude::*;

/// Counts its presses from `start`.
#[component]
fn Counter(
    ctx: &dyn BuildContext,
    start: u32,
    #[state(ctx.signal(start))] count: Signal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("{start}: {}", count.get(ctx))))
        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
}

/// Gives a counter a `start` that the button above it raises.
#[component]
fn Raised(ctx: &dyn BuildContext, #[state(ctx.signal(1))] start: Signal<u32>) -> impl IntoView {
    Column::new((
        RawButton::new(Text::new("raise")).on_pressed(move |ctx| start.update(ctx, |n| *n += 1)),
        Counter {
            start: start.get(ctx),
        },
    ))
}

#[test]
fn a_state_is_made_once_and_outlives_a_new_parameter() {
    let mut t = Tester::mount(Raised);
    t.tap(&find::button("1: 1"));
    t.expect(&find::text("1: 2"), exists());

    t.tap(&find::button("raise"));

    t.expect(&find::text("2: 2"), exists());
    t.finish();
}

/// What a build borrows, and what it is handed a copy of.
#[component]
fn Order(title: &str, lines: &[u32], total: &Rc<Cell<u32>>, mut shown: u32) -> impl IntoView {
    shown += lines.iter().sum::<u32>();
    total.set(shown);
    Text::new(format!("{title}: {shown}"))
}

#[test]
fn a_reference_is_borrowed_from_the_view_that_owns_the_value() {
    let total = Rc::new(Cell::new(0));
    let mut t = Tester::mount(Order {
        title: "order".to_owned(),
        lines: vec![3, 4],
        total: Rc::clone(&total),
        shown: 10,
    });

    t.expect(&find::text("order: 17"), exists());
    assert_eq!(total.get(), 17);
    t.finish();
}

/// A state made of the one before it, and of a parameter.
#[component]
fn Basket(
    ctx: &dyn BuildContext,
    price: u32,
    #[state(ctx.signal(2))] count: Signal<u32>,
    #[state(ctx.computed(move |s| count.get(s) * price))] sum: ReadSignal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("sum {}", sum.get(ctx))))
        .on_pressed(move |ctx| count.set(ctx, 5))
}

#[test]
fn a_state_reads_the_parameters_and_the_states_before_it() {
    let mut t = Tester::mount(Basket { price: 10 });

    t.tap(&find::button("sum 20"));

    t.expect(&find::text("sum 50"), exists());
    t.finish();
}

/// A page of any view, that shows it while it is open.
#[component]
fn Foldable<V: View + Clone, const DEPTH: usize>(
    ctx: &dyn BuildContext,
    child: V,
    #[state(ctx.signal(true))] open: Signal<bool>,
) -> impl IntoView {
    if !open.get(ctx) {
        return Text::new(format!("closed at {DEPTH}")).boxed();
    }
    Column::new((
        RawButton::new(Text::new("close")).on_pressed(move |ctx| open.set(ctx, false)),
        child,
    ))
    .boxed()
}

#[test]
fn a_component_has_type_parameters_and_returns_early() {
    let mut t = Tester::mount(Foldable::<_, 3> {
        child: Text::new("inside"),
    });
    t.expect(&find::text("inside"), exists());

    t.tap(&find::button("close"));

    t.expect(&find::text("closed at 3"), exists());
    t.expect(&find::text("inside"), gone());
    t.finish();
}

/// A row that keeps its count wherever its list puts it.
#[component]
fn Row3(
    ctx: &dyn BuildContext,
    #[view(key)] key: ValueKey<u32>,
    name: &str,
    #[state(ctx.signal(0))] count: Signal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("{name} {}", count.get(ctx))))
        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
}

#[component]
fn Rows(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(vec![1, 2]))] order: Signal<Vec<u32>>,
) -> impl IntoView {
    let rows = order.get(ctx).into_iter().map(|id| Row3 {
        key: ValueKey::new(id),
        name: format!("row {id}"),
    });
    Column::new((
        RawButton::new(Text::new("turn")).on_pressed(move |ctx| order.update(ctx, |o| o.reverse())),
        Column::new(rows.collect::<Vec<_>>()),
    ))
}

#[test]
fn a_key_parameter_is_the_key_of_the_view() {
    let mut t = Tester::mount(Rows);
    t.tap(&find::button("row 1 0"));

    t.tap(&find::button("turn"));

    t.expect(&find::text("row 1 1"), exists());
    t.expect(&find::text("row 2 0"), exists());
    t.finish();
}

/// Counts its builds in a cell the test holds.
#[component]
#[derive(PartialEq)]
fn Counted(label: &'static str, builds: Rc<Cell<u32>>) -> impl IntoView {
    builds.set(builds.get() + 1);
    Text::new(label)
}

#[component]
fn CountedParent(
    ctx: &dyn BuildContext,
    builds: Rc<Cell<u32>>,
    #[state(ctx.signal(0))] presses: Signal<u32>,
) -> impl IntoView {
    Column::new((
        RawButton::new(Text::new(format!("press {}", presses.get(ctx))))
            .on_pressed(move |ctx| presses.update(ctx, |n| *n += 1)),
        Counted {
            label: "counted",
            builds,
        },
    ))
}

#[test]
fn a_component_handed_back_equal_is_not_built_again() {
    let builds = Rc::new(Cell::new(0));
    let mut t = Tester::mount(CountedParent {
        builds: Rc::clone(&builds),
    });

    t.tap(&find::button("press 0"));

    t.expect(&find::text("press 1"), exists());
    assert_eq!(builds.get(), 1);
    t.finish();
}

/// A tally whose states read its parameters in every way an expression can, and whose body reads
/// the last of them alone: no part of the expansion warns of the rest.
#[component]
#[expect(
    unused_variables,
    reason = "the lint is met in the body and nowhere else"
)]
fn Tally(
    ctx: &dyn BuildContext,
    unit: &str,
    mut step: u32,
    #[state(ctx.signal(format!("{unit}s")))] plural: Signal<String>,
    #[state(ctx.computed(move |s| plural.get(s)))] shown: ReadSignal<String>,
    #[state(Cell::new(0))] builds: &Cell<u32>,
) -> impl IntoView {
    step += 1;
    builds.set(builds.get() + 1);
    let spare = 0;
    RawButton::new(Text::new(format!(
        "{step} {} in build {}",
        shown.get(ctx),
        builds.get()
    )))
    .on_pressed(move |ctx| plural.set(ctx, "steps".to_owned()))
}

#[test]
fn a_cell_of_the_state_keeps_what_a_build_writes() {
    let mut t = Tester::mount(Tally {
        unit: "step".to_owned(),
        step: 2,
    });
    t.tap(&find::button("3 steps in build 1"));
    t.finish();

    let mut t = Tester::mount(Tally {
        unit: "metre".to_owned(),
        step: 2,
    });
    t.tap(&find::button("3 metres in build 1"));
    t.expect(&find::text("3 steps in build 2"), exists());
    t.finish();
}

mod board {
    /// A square with a stone of `0` or `1` on it.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Cell(pub(super) u8);
}

/// A derive's attributes on a parameter reach the field.
#[component]
#[derive(Inspect)]
#[view(inspect)]
fn Square(
    #[inspect(default = 0)] column: u32,
    #[inspect(skip)] stone: board::Cell,
) -> impl IntoView {
    Text::new(format!("{column}: {}", stone.0))
}

#[test]
fn a_parameter_passes_the_attributes_of_a_derive_on() {
    let square = Square {
        column: 4,
        stone: board::Cell(1),
    };
    assert_eq!(square.kind(), "Square");
    let mut t = Tester::mount(square);
    t.expect(&find::text("4: 1"), exists());
    t.finish();
}

/// Writes a component over types a macro was given.
macro_rules! labelled {
    ($name:ident, $ctx:ty, $label:ty) => {
        #[component]
        fn $name(_ctx: $ctx, label: $label) -> impl IntoView {
            Text::new(label.to_owned())
        }
    };
}

labelled!(Labelled, &dyn BuildContext, &str);

#[test]
fn a_type_given_to_a_macro_is_read_as_it_was_written() {
    let mut t = Tester::mount(Labelled {
        label: "given".to_owned(),
    });
    t.expect(&find::text("given"), exists());
    t.finish();
}
