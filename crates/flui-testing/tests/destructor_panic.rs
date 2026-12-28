//! A removed view whose destructor panics once the frame is out, as a test sees it (ADR-0541 §4):
//! the frame is presented, and the test fails at its next pump, verb or end unless it takes the
//! report with `take_destructor_panics`, on the headless host and the scenario tester alike.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::panic::payload_text;
use flui_testing::host::{DestructorPanicSeen, HeadlessHost, HeadlessWindow};
use flui_testing::scenario::Tester;
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{SizedBox, Text};

struct Fails;

impl Drop for Fails {
    fn drop(&mut self) {
        panic!("the view's destructor fails");
    }
}

#[derive(Clone, StatelessView)]
struct Failing {
    _fails: Rc<Fails>,
}

impl StatelessView for Failing {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// Shows a [`Failing`] of its own while `shown`.
#[derive(Clone, StatefulView)]
struct Toggle {
    shown: SharedSignal<bool>,
}

struct ToggleState {
    shown: Signal<bool>,
}

impl StatefulView for Toggle {
    type State = ToggleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ToggleState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Toggle> for ToggleState {
    fn build(&self, _view: &Toggle, ctx: &dyn BuildContext) -> impl IntoView {
        if self.shown.get(ctx) {
            Failing {
                _fails: Rc::new(Fails),
            }
            .boxed()
        } else {
            Text::new("nothing").boxed()
        }
    }
}

/// Runs `test`, which either took the report or is failed by it.
fn judge(row: &str, takes: bool, test: impl FnOnce()) {
    match catch_unwind(AssertUnwindSafe(test)) {
        Ok(()) => assert!(takes, "{row}: the panic no test took is raised"),
        Err(payload) => {
            let text = payload_text(&*payload).unwrap_or_default();
            assert!(
                !takes && text.contains("Failing") && text.contains("the view's destructor fails"),
                "{row}, takes {takes}: {text}"
            );
        }
    }
}

fn assert_one(taken: &[DestructorPanicSeen]) {
    let [panic] = taken else {
        panic!("one report, got {taken:?}");
    };
    assert_eq!(panic.destroyed, std::any::type_name::<Failing>());
    assert_eq!(panic.message, "the view's destructor fails");
}

#[test]
fn a_late_destructor_that_panics_fails_the_test_unless_taken() {
    for takes in [false, true] {
        let shown = SharedSignal::new(true);
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 40));
        host.attach(&Toggle {
            shown: shown.clone(),
        })
        .expect("a fresh host has no root yet");
        let _ = host.pump(Duration::ZERO);
        shown.set(false);
        assert!(host.pump(Duration::ZERO).presented(), "the frame is shown");
        judge("host", takes, || {
            if takes {
                assert_one(&host.take_destructor_panics());
            }
            let _ = host.pump(Duration::ZERO);
        });

        let shown = SharedSignal::new(true);
        judge("tester", takes, || {
            let mut t = Tester::mount(Toggle {
                shown: shown.clone(),
            });
            shown.set(false);
            t.pump();
            if takes {
                assert_one(&t.take_destructor_panics());
            }
            t.finish();
        });
    }
    judge("the unmount at the end", false, || {
        Tester::mount(Toggle {
            shown: SharedSignal::new(true),
        })
        .finish();
    });
}
