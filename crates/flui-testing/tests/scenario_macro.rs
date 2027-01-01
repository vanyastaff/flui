//! `scenarios!` (ADR-0400 §1): scenarios over any connection, listed once with their root and
//! window, run as a headless `#[test]` each, named after the scenario, and visited by `each` in
//! the order listed.

use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{Connection, Headless, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView};
use flui_widgets::{Center, Column, RawButton, SizedBox, Text};

/// A count and a button that increments it.
#[derive(Clone, StatefulView)]
struct Counter;

struct CounterState {
    count: Signal<u32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        Center::new().child(Column::new((
            Text::new(format!("count {}", count.get(ctx))),
            SizedBox::height(16.0),
            RawButton::new(Text::new("Increment"))
                .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
        )))
    }
}

/// The root the scenarios mount.
fn counter() -> Counter {
    Counter
}

/// A press increments the count.
fn increments<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::button("Increment"));
    t.expect(&find::text("count 1"), exists());
}

/// The button sits at the centre of the 480 by 320 window the list names.
fn is_centred_in_the_window_it_names<C: Connection>(t: &mut Tester<C>) {
    let button = t.rect(&find::button("Increment"));
    let centre = button.x + button.width / 2.0;
    assert!((centre - 240.0).abs() <= 1.0, "{button:?}");
}

/// Expects a count no press made: its test fails, and is reported under this name.
fn fails_under_its_own_name<C: Connection>(t: &mut Tester<C>) {
    t.expect(&find::text("count 7"), exists());
}

flui_testing::scenarios! {
    root: counter,
    window: WindowSpec::new(480, 320),
    [
        increments,
        is_centred_in_the_window_it_names,
        #[should_panic(expected = "count 7")]
        fails_under_its_own_name,
    ]
}

/// `each` visits the scenarios by name in the order listed, and each instance runs over a
/// connection of the caller's: the two that pass pass again over a tester mounted here.
#[test]
fn each_visits_the_scenarios_in_the_order_listed() {
    let mut names = Vec::new();
    each::<Headless>(|name, scenario| {
        names.push(name);
        if name != "fails_under_its_own_name" {
            let mut t = Tester::mount_in(counter(), TestWindow::new(WindowSpec::new(480, 320)));
            scenario(&mut t);
            t.finish();
        }
    });
    assert_eq!(
        names,
        [
            "increments",
            "is_centred_in_the_window_it_names",
            "fails_under_its_own_name"
        ]
    );
}

/// The `#[test]` a scenario is run as is named after it, under `headless`: a failure is
/// reported as `…::headless::<scenario>`.
#[test]
fn a_scenarios_test_is_named_after_it() {
    for (test, scenario) in [
        (
            std::any::type_name_of_val(&headless::increments),
            "increments",
        ),
        (
            std::any::type_name_of_val(&headless::fails_under_its_own_name),
            "fails_under_its_own_name",
        ),
    ] {
        assert!(
            test.ends_with(&format!("scenario_macro::headless::{scenario}")),
            "{test}"
        );
    }
}

/// The end of a scenario's test is the tester's `finish`: a scenario that passes every step
/// of its own but leaves an animation running fails at that end, under its own name.
mod ending {
    use std::time::Duration;

    use flui_testing::scenario::{Connection, Tester, WindowSpec};
    use flui_view::StatefulView;
    use flui_view::prelude::*;
    use flui_widgets::Text;

    /// A repeating animation, which keeps the window from settling.
    #[derive(Clone, StatefulView)]
    struct Spinner;

    struct SpinnerState {
        controller: flui_animation::DrivenController,
    }

    impl StatefulView for Spinner {
        type State = SpinnerState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            SpinnerState {
                controller: flui_animation::AnimationController::builder(Duration::from_millis(
                    300,
                ))
                .build_on(None),
            }
        }
    }

    impl ViewState<Spinner> for SpinnerState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            self.controller
                .rebind(flui_view::environment::AnimationRegistryScope::maybe_of(ctx).as_ref())
                .expect("the window's frame registry takes the controller");
            let _ = self
                .controller
                .controller()
                .repeat(flui_animation::RepeatMode::Restart);
        }

        fn build(&self, _view: &Spinner, _ctx: &dyn BuildContext) -> impl IntoView {
            Text::new("spinning")
        }
    }

    fn spinner() -> Spinner {
        Spinner
    }

    /// Does nothing: only the end of its test can fail it.
    fn leaves_an_animation_running<C: Connection>(_t: &mut Tester<C>) {}

    flui_testing::scenarios! {
        root: spinner,
        window: WindowSpec::default(),
        [
            #[should_panic(expected = "Ticker, cleared by NextFrame")]
            leaves_an_animation_running,
        ]
    }
}
