//! Values worked out from other sources (ADR-0640).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_view::__runtime::BuildOwner;
use flui_view::prelude::*;
use flui_view::{ComputeScope, Model, Reactive, ReadSignal, SignalError};

type Calls = Rc<Cell<u32>>;

/// A graph with no tree: what a computed value does when a callback or a test reads it.
struct Graph {
    signals: Reactive,
    writer: WriterSource,
    _owner: BuildOwner,
}

impl Graph {
    fn new() -> Self {
        let owner = BuildOwner::new();
        Self {
            signals: owner.signal_graph().clone(),
            writer: owner.writer_source(),
            _owner: owner,
        }
    }

    fn set<T: 'static>(&self, signal: Signal<T>, value: T) {
        self.writer
            .write(|ctx| signal.set(ctx, value))
            .expect("the signal is live and nothing builds");
    }

    fn read<T: Clone + 'static>(&self, value: ReadSignal<T>) -> T {
        value
            .peek(&self.signals, T::clone)
            .expect("the value is live and its sources are too")
    }

    /// A computed value and the count of its runs.
    fn counted<T: PartialEq + 'static>(
        &self,
        compute: impl Fn(&ComputeScope<'_>) -> T + 'static,
    ) -> (ReadSignal<T>, Calls) {
        let runs = Calls::default();
        let counted = Rc::clone(&runs);
        let value = self.signals.computed(move |scope| {
            counted.set(counted.get() + 1);
            compute(scope)
        });
        (value, runs)
    }
}

#[test]
fn a_computed_value_runs_at_its_first_read_and_after_a_source_changed() {
    let graph = Graph::new();
    let price = graph.signals.signal(3_u32);
    let (total, runs) = graph.counted(move |s| price.get(s) * 2);
    assert_eq!(runs.get(), 0, "nobody read it yet");

    assert_eq!((graph.read(total), graph.read(total)), (6, 6));
    assert_eq!(runs.get(), 1, "the second read takes the kept value");

    graph.set(price, 4);
    graph.set(price, 5);
    assert_eq!(runs.get(), 1, "a write runs nothing");
    assert_eq!(graph.read(total), 10, "a read right after a write sees it");
    assert_eq!(runs.get(), 2);
}

#[test]
fn a_diamond_never_shows_two_generations_of_its_source() {
    let graph = Graph::new();
    let items = graph.signals.signal(vec![10, 20, 30]);
    let cursor = graph.signals.signal(2_usize);
    let last = graph.signals.computed(move |s| items.with(s, Vec::len) - 1);
    let at = graph
        .signals
        .computed(move |s| cursor.get(s).min(last.get(s)));
    // Indexes past the end if `at` is read before the shorter list reached it.
    let (current, runs) = graph.counted(move |s| items.with(s, |items| items[at.get(s)]));
    assert_eq!(graph.read(current), 30);

    graph.set(items, vec![10]);

    assert_eq!(graph.read(current), 10);
    assert_eq!(runs.get(), 2, "one run for one write, by both paths");
}

#[test]
fn an_equal_result_stops_the_values_behind_it() {
    let graph = Graph::new();
    let age = graph.signals.signal(20_u32);
    let (adult, adult_runs) = graph.counted(move |s| age.get(s) >= 18);
    let (label, label_runs) =
        graph.counted(move |s| if adult.get(s) { "welcome" } else { "too young" });
    assert_eq!(graph.read(label), "welcome");

    graph.set(age, 21);
    assert_eq!(graph.read(label), "welcome");
    assert_eq!((adult_runs.get(), label_runs.get()), (2, 1));

    graph.set(age, 7);
    assert_eq!(graph.read(label), "too young");
    assert_eq!((adult_runs.get(), label_runs.get()), (3, 2));
}

#[test]
fn a_value_depends_on_what_its_last_run_read() {
    let graph = Graph::new();
    let short = graph.signals.signal(true);
    let (a, b) = (graph.signals.signal(1), graph.signals.signal(2));
    let (shown, runs) = graph.counted(move |s| if short.get(s) { a.get(s) } else { b.get(s) });
    assert_eq!(graph.read(shown), 1);

    graph.set(b, 20);
    assert_eq!((graph.read(shown), runs.get()), (1, 1), "b was not read");

    graph.set(short, false);
    assert_eq!((graph.read(shown), runs.get()), (20, 2));

    graph.set(a, 10);
    assert_eq!(
        (graph.read(shown), runs.get()),
        (20, 2),
        "a is read no more"
    );
    graph.set(b, 21);
    assert_eq!((graph.read(shown), runs.get()), (21, 3));
}

#[derive(Clone, PartialEq, Observable)]
struct Form {
    name: String,
    note: String,
}

#[test]
fn a_value_depends_on_the_fields_it_read() {
    let graph = Graph::new();
    let form: Model<Form> = graph.signals.model(Form {
        name: String::new(),
        note: String::new(),
    });
    let (named, runs) = graph.counted(move |s| form.name().with(s, |name| !name.is_empty()));
    assert!(!graph.read(named));

    let write = |field: fn(Model<Form>) -> flui_view::Field<Form, String>, text: &str| {
        graph
            .writer
            .write(|ctx| field(form).set(ctx, text.to_owned()))
            .expect("the model is live");
    };
    write(Model::note, "a long note");
    assert!(!graph.read(named));
    assert_eq!(runs.get(), 1, "the note is another field");

    write(Model::name, "Ada");
    assert!(graph.read(named));
    assert_eq!(runs.get(), 2);
}

#[test]
fn a_sum_of_many_sources_follows_each_of_them() {
    let graph = Graph::new();
    let cells: Rc<[Signal<u64>]> = (0..1000).map(|_| graph.signals.signal(1_u64)).collect();
    let read = Rc::clone(&cells);
    // Each source twice, so that a second read of a run finds the first.
    let (sum, runs) = graph.counted(move |s| {
        read.iter().map(|cell| cell.get(s)).sum::<u64>()
            + read.iter().map(|cell| cell.get(s)).sum::<u64>()
    });
    assert_eq!(graph.read(sum), 2000);

    for (changed, cell) in cells.iter().enumerate() {
        graph.set(*cell, 2);
        assert_eq!(graph.read(sum), 2000 + 2 * (changed as u64 + 1));
    }
    assert_eq!(runs.get(), 1001);
}

#[test]
fn a_write_or_a_creation_inside_a_computed_value_is_refused() {
    let graph = Graph::new();
    let source = graph.signals.signal(1_u32);
    let refusals = Rc::new(RefCell::new(Vec::new()));
    let (told, signals, writer) = (
        Rc::clone(&refusals),
        graph.signals.clone(),
        graph.writer.clone(),
    );
    let value = graph.signals.computed(move |s| {
        let mut told = told.borrow_mut();
        told.extend(writer.write(|ctx| source.set(ctx, 9)).err());
        told.extend(signals.try_signal(0_u8).err());
        told.extend(signals.try_computed(|_| 0_u8).err());
        source.get(s)
    });

    assert_eq!(graph.read(value), 1, "the write changed nothing");

    let index = value.slot().index();
    assert_eq!(
        *refusals.borrow(),
        [
            SignalError::WrittenDuringCompute { index },
            SignalError::CreatedDuringCompute { index },
            SignalError::CreatedDuringCompute { index },
        ]
    );
    graph.set(source, 2);
    assert_eq!(graph.read(value), 2, "a write after the run is taken");
}

#[test]
fn a_value_that_reads_itself_gets_an_error_and_not_a_recursion() {
    let graph = Graph::new();
    let itself: Rc<Cell<Option<ReadSignal<u32>>>> = Rc::default();
    let inside = Rc::clone(&itself);
    let value = graph.signals.computed(move |s| {
        let itself = inside.get().expect("set before the first read");
        match itself.try_get(s) {
            Err(SignalError::Reentrant { .. }) => 7,
            other => panic!("a cycle is refused, got {other:?}"),
        }
    });
    itself.set(Some(value));

    assert_eq!(graph.read(value), 7);
}

#[test]
fn a_value_that_panicked_is_worked_out_after_its_source_changed() {
    let graph = Graph::new();
    let divisor = graph.signals.signal(2_u32);
    let share = graph.signals.computed(move |s| 12 / divisor.get(s));
    let label = graph
        .signals
        .computed(move |s| format!("{} each", share.get(s)));
    assert_eq!(graph.read(label), "6 each");

    graph.set(divisor, 0);
    for _ in 0..2 {
        let failed = flui_foundation::panic::catch(|| graph.read(label));
        assert_eq!(
            failed.expect_err("the division fails").text(),
            Some("attempt to divide by zero"),
            "each read meets the panic"
        );
    }
    assert!(
        graph.signals.try_signal(0_u8).is_ok(),
        "no run is left open behind the panic"
    );

    graph.set(divisor, 4);
    assert_eq!(graph.read(label), "3 each");
}

#[test]
fn a_released_value_leaves_its_sources_and_drops_its_closure() {
    let graph = Graph::new();
    let held = Rc::new(7_u32);
    let source = graph.signals.signal(1_u32);
    let captured = Rc::clone(&held);
    let value = graph.signals.computed(move |s| {
        assert_eq!(*captured, 7);
        source.get(s)
    });
    let behind = graph
        .signals
        .computed(move |s| value.try_get(s).unwrap_or(0));
    assert_eq!(graph.read(behind), 1);

    graph.signals.release(value.slot());

    assert_eq!(Rc::strong_count(&held), 1, "the closure is gone");
    graph.set(source, 2);
    assert_eq!(
        graph.read(behind),
        1,
        "a release changes no reader, as for a signal"
    );
    assert!(matches!(
        value.peek(&graph.signals, |_| ()),
        Err(SignalError::Released { .. })
    ));
}

#[test]
fn a_long_chain_is_worked_out_past_the_stack_of_the_thread() {
    const LINKS: u32 = 10_000;
    let graph = Graph::new();
    let first = graph.signals.signal(0_u32);
    let mut last: ReadSignal<u32> = first.into();
    for _ in 0..LINKS {
        let before = last;
        last = graph.signals.computed(move |s| before.get(s) + 1);
    }
    assert_eq!(graph.read(last), LINKS);

    graph.set(first, 5);
    assert_eq!(graph.read(last), LINKS + 5);
}

/// Random graphs under random writes: each read gives what working everything out anew gives,
/// and a value runs at most once for the writes since its last read.
#[test]
fn a_random_graph_answers_as_if_everything_was_worked_out_anew() {
    const SIGNALS: usize = 6;
    const VALUES: usize = 24;
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut below = move |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % limit as u64) as usize
    };
    for _ in 0..20 {
        let graph = Graph::new();
        let signals: Vec<Signal<u64>> = (0..SIGNALS).map(|_| graph.signals.signal(0)).collect();
        let mut sources: Vec<ReadSignal<u64>> = signals.iter().map(|&s| s.into()).collect();
        // The value at `i` takes its first source, and the second only when the first is odd.
        let mut shapes: Vec<(usize, usize)> = Vec::new();
        let mut runs: Vec<Calls> = Vec::new();
        for _ in 0..VALUES {
            let (first, second) = (below(sources.len()), below(sources.len()));
            let (one, other) = (sources[first], sources[second]);
            let (value, count) = graph.counted(move |s| {
                let one = one.get(s);
                // Few results, so that many come out equal.
                (one + if one % 2 == 1 { other.get(s) } else { 1 }) % 5
            });
            sources.push(value);
            shapes.push((first, second));
            runs.push(count);
        }
        let mut held = [0_u64; SIGNALS];
        for _ in 0..300 {
            for _ in 0..below(3) {
                let (at, value) = (below(SIGNALS), below(4) as u64);
                held[at] = value;
                graph.set(signals[at], value);
            }
            let mut expected = held.to_vec();
            for &(first, second) in &shapes {
                let one = expected[first];
                expected.push((one + if one % 2 == 1 { expected[second] } else { 1 }) % 5);
            }
            let before: Vec<u32> = runs.iter().map(|count| count.get()).collect();
            for _ in 0..3 {
                let asked = SIGNALS + below(VALUES);
                assert_eq!(graph.read(sources[asked]), expected[asked]);
            }
            for (count, before) in runs.iter().zip(before) {
                assert!(
                    count.get() <= before + 1,
                    "a value ran twice for one change"
                );
            }
        }
    }
}

#[test]
fn a_value_released_by_its_own_closure_is_gone_and_leaves_no_edge() {
    let graph = Graph::new();
    let source = graph.signals.signal(1_u32);
    let itself: Rc<Cell<Option<ReadSignal<u32>>>> = Rc::default();
    let (inside, signals) = (Rc::clone(&itself), graph.signals.clone());
    let value = graph.signals.computed(move |s| {
        let itself = inside.get().expect("set before the first read");
        signals.release(itself.slot());
        source.get(s)
    });
    itself.set(Some(value));

    assert!(matches!(
        value.peek(&graph.signals, |_| ()),
        Err(SignalError::Released { .. })
    ));

    // The slot goes to another value, which the old one's reads do not wake.
    let (next, runs) = graph.counted(|_| 5_u32);
    assert_eq!(next.slot().index(), value.slot().index());
    assert_eq!(graph.read(next), 5);
    graph.set(source, 2);
    assert_eq!((graph.read(next), runs.get()), (5, 1));
}

#[test]
fn an_old_value_whose_destructor_panics_gives_way_to_the_new_one() {
    #[derive(PartialEq)]
    struct Brittle(u32);
    impl Drop for Brittle {
        fn drop(&mut self) {
            assert_ne!(self.0, 1, "the first value breaks");
        }
    }
    let graph = Graph::new();
    let source = graph.signals.signal(1_u32);
    let value = graph.signals.computed(move |s| Brittle(source.get(s)));
    let read = || value.peek(&graph.signals, |value| value.0);
    assert_eq!(read(), Ok(1));
    graph.set(source, 2);

    let dropped = flui_foundation::panic::catch(read);

    assert!(dropped.is_err(), "the destructor's panic is raised");
    assert_eq!(read(), Ok(2), "the new value was in place before it");
}

#[test]
fn a_source_read_on_both_sides_of_a_nested_run_is_one_read() {
    let graph = Graph::new();
    let source = graph.signals.signal(1_u32);
    let inner = graph.signals.computed(move |s| source.get(s) * 10);
    let outer = graph.signals.computed(move |s| {
        let before = source.try_get(s).unwrap_or(0);
        let inner = inner.try_get(s).unwrap_or(0);
        before + inner + source.try_get(s).unwrap_or(0)
    });
    assert_eq!(graph.read(outer), 12);

    graph.signals.release(source.slot());

    assert_eq!(graph.read(outer), 12);
    graph.signals.release(outer.slot());
}

#[test]
fn a_source_of_a_value_that_failed_again_and_again_is_released_cleanly() {
    let graph = Graph::new();
    let source = graph.signals.signal(0_u32);
    let share = graph.signals.computed(move |s| 12 / source.get(s));
    for _ in 0..3 {
        assert!(flui_foundation::panic::catch(|| graph.read(share)).is_err());
    }

    graph.signals.release(source.slot());

    graph.signals.release(share.slot());
    assert_eq!(graph.signals.live_slot_count(), 0);
}

/// A closure that releases a source moves the reads behind it; each is still verified.
#[test]
fn a_source_released_while_a_value_is_verified_hides_no_change() {
    let graph = Graph::new();
    let (a, b) = (graph.signals.signal(1_u32), graph.signals.signal(1_u32));
    let first: Rc<Cell<Option<ReadSignal<u32>>>> = Rc::default();
    let (inside, signals) = (Rc::clone(&first), graph.signals.clone());
    let fleeting = graph.signals.computed(move |s| {
        let a = a.get(s);
        if a == 2 {
            signals.release(inside.get().expect("set before the first read").slot());
        }
        a
    });
    first.set(Some(fleeting));
    let steady = graph.signals.computed(move |s| b.get(s) * 10);
    let sum = graph
        .signals
        .computed(move |s| fleeting.try_get(s).unwrap_or(0) + steady.get(s));
    assert_eq!(graph.read(sum), 11);

    graph.set(a, 2);
    graph.set(b, 2);

    assert_eq!(graph.read(sum), 20, "the change of `steady` is not missed");
}

#[test]
fn a_slot_released_during_a_run_wakes_nobody_for_its_next_source() {
    let graph = Graph::new();
    let fleeting = graph.signals.signal(1_u32);
    let signals = graph.signals.clone();
    let (value, runs) = graph.counted(move |s| {
        let read = fleeting.try_get(s).unwrap_or(0);
        signals.release(fleeting.slot());
        read
    });
    assert_eq!(graph.read(value), 1);

    let next = graph.signals.signal(5_u32);
    assert_eq!(next.slot().index(), fleeting.slot().index());
    graph.set(next, 6);

    assert_eq!((graph.read(value), runs.get()), (1, 1));
}

#[test]
fn a_value_whose_source_failed_at_its_first_read_hears_of_the_good_one() {
    let graph = Graph::new();
    let divisor = graph.signals.signal(0_u32);
    let share = graph.signals.computed(move |s| 12 / divisor.get(s));
    // Goes on after the panic, so it is current and only its edge can wake it.
    let shown = graph.signals.computed(move |s| {
        flui_foundation::panic::catch(|| share.get(s)).map_or_else(
            |caught| {
                flui_foundation::panic::discard_payload(caught.into_payload());
                "no share".to_owned()
            },
            |share| share.to_string(),
        )
    });
    assert_eq!(graph.read(shown), "no share");

    graph.set(divisor, 4);

    assert_eq!(graph.read(shown), "3");
}

#[test]
fn a_destructor_of_the_old_value_writes_nothing() {
    struct Writes {
        value: u32,
        write: Rc<dyn Fn() -> Result<(), SignalError>>,
        seen: Rc<RefCell<Vec<Result<(), SignalError>>>>,
    }
    impl PartialEq for Writes {
        fn eq(&self, other: &Self) -> bool {
            self.value == other.value
        }
    }
    impl Drop for Writes {
        fn drop(&mut self) {
            let outcome = (self.write)();
            self.seen.borrow_mut().push(outcome);
        }
    }
    let graph = Graph::new();
    let source = graph.signals.signal(1_u32);
    let writer = graph.writer.clone();
    let write: Rc<dyn Fn() -> Result<(), SignalError>> =
        Rc::new(move || writer.write(|ctx| source.update(ctx, |value| *value += 1)));
    let seen = Rc::default();
    let told = Rc::clone(&seen);
    let value = graph.signals.computed(move |s| Writes {
        value: source.get(s),
        write: Rc::clone(&write),
        seen: Rc::clone(&told),
    });
    let read = || value.peek(&graph.signals, |value| value.value);
    assert_eq!(read(), Ok(1));
    graph.set(source, 5);

    assert_eq!(read(), Ok(5));

    let index = value.slot().index();
    assert_eq!(
        *seen.borrow(),
        [Err(SignalError::WrittenDuringCompute { index })]
    );
}

#[test]
fn a_value_of_one_window_writes_no_signal_of_another() {
    let shared = flui_view::__runtime::BuildInProgress::new();
    let mut owners = [BuildOwner::new(), BuildOwner::new()];
    for owner in &mut owners {
        owner.set_build_in_progress(shared.clone());
    }
    let [one, other] = &owners;
    let elsewhere = other.signal_graph().signal(1_u32);
    let writer = other.writer_source();
    let value = one
        .signal_graph()
        .computed(move |_| writer.write(|ctx| elsewhere.set(ctx, 2)).is_err());

    assert_eq!(value.peek(one.signal_graph(), |refused| *refused), Ok(true));
    assert_eq!(elsewhere.peek(other.signal_graph(), |kept| *kept), Ok(1));
}
