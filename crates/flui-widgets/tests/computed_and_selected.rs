//! Elements that read a computed value or the selection of one key among many (ADR-0640), and
//! the builder that gives a read an element of its own.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::{Headless, TestWindow, Tester, UnobservedWindow};
use flui_view::{Reactive, SelectedKey, WriterSource};
use flui_widgets::prelude::*;

type Calls = Rc<Cell<u32>>;
type ShowText = Rc<dyn Fn(&dyn BuildContext) -> String>;

/// Shows what `show` makes of the context, and counts its builds.
#[derive(Clone, StatelessView)]
struct CountingText {
    show: ShowText,
    builds: Calls,
}

impl CountingText {
    fn new(show: impl Fn(&dyn BuildContext) -> String + 'static) -> Self {
        Self {
            show: Rc::new(show),
            builds: Calls::default(),
        }
    }
}

impl StatelessView for CountingText {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new((self.show)(ctx))
    }
}

type Window = Tester<Headless<UnobservedWindow>>;

/// A window with nothing in it, its graph and the handle that writes it.
fn window() -> (Window, Reactive, WriterSource) {
    let mut window = Tester::mount_unobserved(SizedBox::square(1.0), TestWindow::default());
    let (signals, writer) = (window.platform().signals(), window.platform().writer());
    (window, signals, writer)
}

#[test]
fn readers_are_rebuilt_only_when_the_result_changed() {
    let (mut window, signals, writer) = window();
    let invalid = signals.signal(3_u32);
    let can_save = signals.computed(move |s| invalid.get(s) == 0);
    let button = CountingText::new(move |ctx| format!("can save: {}", can_save.get(ctx)));
    window.replace_root(Column::new((button.clone(),)));
    window.pump();
    assert_eq!(button.builds.get(), 1);

    for left in [2, 1] {
        writer
            .write(|ctx| invalid.set(ctx, left))
            .expect("the signal is live");
        window.pump();
    }
    assert_eq!(button.builds.get(), 1, "the answer is no all the time");

    writer
        .write(|ctx| invalid.set(ctx, 0))
        .expect("the signal is live");
    window.pump();
    assert_eq!(button.builds.get(), 2);
    window.finish();
}

#[test]
fn a_value_read_in_a_callback_still_wakes_its_elements() {
    let (mut window, signals, writer) = window();
    let count = signals.signal(1_u32);
    let double = signals.computed(move |s| count.get(s) * 2);
    let counting_text = CountingText::new(move |ctx| double.get(ctx).to_string());
    window.replace_root(counting_text.clone());
    window.pump();

    writer
        .write(|ctx| count.set(ctx, 2))
        .expect("the signal is live");
    assert_eq!(double.peek(&signals, |double| *double), Ok(4));
    window.pump();

    assert_eq!(counting_text.builds.get(), 2);
    window.finish();
}

#[test]
fn a_value_no_element_reads_any_more_is_not_worked_out() {
    let (mut window, signals, writer) = window();
    let source = signals.signal(1_u32);
    let runs = Calls::default();
    let counted = Rc::clone(&runs);
    let value = signals.computed(move |s| {
        counted.set(counted.get() + 1);
        source.get(s)
    });
    window.replace_root(CountingText::new(move |ctx| value.get(ctx).to_string()));
    window.pump();
    window.replace_root(SizedBox::square(1.0));
    window.pump();

    writer
        .write(|ctx| source.set(ctx, 2))
        .expect("the signal is live");
    window.pump();

    assert_eq!(runs.get(), 1);
    window.finish();
}

#[test]
fn a_value_that_fails_shows_the_error_view_until_its_source_is_good_again() {
    let (mut window, signals, writer) = window();
    let divisor = signals.signal(2_u32);
    let runs = Calls::default();
    let counted = Rc::clone(&runs);
    let share = signals.computed(move |s| {
        counted.set(counted.get() + 1);
        12 / divisor.get(s)
    });
    let counting_text = CountingText::new(move |ctx| share.get(ctx).to_string());
    window.replace_root(counting_text.clone());
    window.pump();

    let mut frame = |value: u32| {
        writer
            .write(|ctx| divisor.set(ctx, value))
            .expect("the signal is live");
        window.pump();
        window.pump();
        (runs.get(), counting_text.builds.get())
    };
    // The drain runs it, then the reader's build runs it again and raises the panic there.
    assert_eq!(frame(0), (3, 2));
    // Equal to what it was before the failure, and still news to who saw the failure.
    assert_eq!(frame(2), (4, 3));
    window.finish();
}

// ============================================================================
// One selected key among many
// ============================================================================

/// A hundred rows over one selection, each with its builds counted.
fn rows(selected: SelectedKey<u32>) -> Vec<CountingText> {
    (0..100)
        .map(|row| {
            CountingText::new(move |ctx| {
                if selected.is(ctx, &row) {
                    "selected"
                } else {
                    "-"
                }
                .to_owned()
            })
        })
        .collect()
}

#[test]
fn a_change_of_the_selection_rebuilds_the_two_rows_and_few_others() {
    let (mut window, signals, writer) = window();
    let selected = signals.selected_key(Some(3_u32));
    let rows = rows(selected);
    window.replace_root(Column::new(rows.clone()));
    window.pump();
    let builds = |row: usize| rows[row].builds.get();

    let changed = writer.write(|ctx| selected.select(ctx, 42));
    window.pump();

    assert_eq!(changed, Ok(true));
    assert_eq!((builds(3), builds(42)), (2, 2));
    let rebuilt: u32 = (0..100).map(|row| builds(row) - 1).sum();
    assert!(
        (2..=6).contains(&rebuilt),
        "two keys of 64 are marked, so about 3 rows of 100 are built; got {rebuilt}"
    );

    let again = writer.write(|ctx| selected.select(ctx, 42));
    window.pump();
    assert_eq!(again, Ok(false));
    assert_eq!(builds(42), 2, "the same key marks nobody");

    let none = writer.write(|ctx| selected.deselect(ctx));
    window.pump();
    assert_eq!(none, Ok(true));
    assert_eq!((builds(42), selected.peek(&signals)), (3, Ok(None)));
    window.finish();
}

#[test]
fn who_reads_the_selected_key_itself_is_rebuilt_at_every_change() {
    let (mut window, signals, writer) = window();
    let selected = signals.selected_key(None::<u32>);
    let title = CountingText::new(move |ctx| format!("{:?}", selected.get(ctx)));
    window.replace_root(title.clone());
    window.pump();

    for row in [1, 2] {
        writer
            .write(|ctx| selected.select(ctx, row))
            .expect("the selection is live");
        window.pump();
    }

    assert_eq!(title.builds.get(), 3);
    window.finish();
}

// ============================================================================
// A read in an element of its own
// ============================================================================

#[test]
fn a_signal_read_in_a_signal_builder_leaves_the_page_around_it_alone() {
    let (mut window, signals, writer) = window();
    let count = signals.signal(0_u32);
    let page_builds = Calls::default();
    let part_builds = Calls::default();

    #[derive(Clone, StatelessView)]
    struct Page {
        count: Signal<u32>,
        built: Calls,
        part_built: Calls,
    }
    impl StatelessView for Page {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            self.built.set(self.built.get() + 1);
            let (count, builds) = (self.count, Rc::clone(&self.part_built));
            SignalBuilder::new(move |ctx| {
                builds.set(builds.get() + 1);
                Text::new(count.get(ctx).to_string())
            })
        }
    }
    window.replace_root(Page {
        count,
        built: Rc::clone(&page_builds),
        part_built: Rc::clone(&part_builds),
    });
    window.pump();

    writer
        .write(|ctx| count.set(ctx, 1))
        .expect("the signal is live");
    window.pump();

    assert_eq!((page_builds.get(), part_builds.get()), (1, 2));
    window.finish();
}

#[test]
fn an_element_whose_first_read_failed_shows_the_value_once_it_is_good() {
    let (mut window, signals, writer) = window();
    let divisor = signals.signal(0_u32);
    let share = signals.computed(move |s| 12 / divisor.get(s));
    let counting_text = CountingText::new(move |ctx| share.get(ctx).to_string());
    window.replace_root(counting_text.clone());
    window.pump();
    assert_eq!(counting_text.builds.get(), 1);

    writer
        .write(|ctx| divisor.set(ctx, 4))
        .expect("the signal is live");
    window.pump();

    assert_eq!(counting_text.builds.get(), 2);
    window.finish();
}

#[test]
fn a_computed_value_leaves_with_the_element_that_made_it() {
    #[derive(Clone, StatefulView)]
    struct Owner;
    struct OwnerState {
        count: Signal<u32>,
        half: ReadSignal<u32>,
    }
    impl StatefulView for Owner {
        type State = OwnerState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> OwnerState {
            let count = ctx.signal(8_u32);
            let half = ctx.computed(move |s| count.get(s) / 2);
            OwnerState { count, half }
        }
    }
    impl ViewState<Owner> for OwnerState {
        fn build(&self, _view: &Owner, ctx: &dyn BuildContext) -> impl IntoView {
            Text::new(format!("{} of {}", self.half.get(ctx), self.count.get(ctx)))
        }
    }
    let (mut window, signals, _writer) = window();
    let before = signals.live_slot_count();
    window.replace_root(Owner);
    window.pump();
    assert_eq!(signals.live_slot_count(), before + 2);

    window.replace_root(SizedBox::square(1.0));
    window.pump();

    assert_eq!(signals.live_slot_count(), before);
    window.finish();
}
