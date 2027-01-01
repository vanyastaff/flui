//! The "setting read by 3×200 cells" of ADR-0074 §8.1: one value read by 600 cells
//! across three screens, changed once through a signal its cells read and once
//! through `setState` on the cells' parent (ADR-0549, Targets).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_testing::FrameReport;
use flui_testing::fixture::Constrain;
use flui_testing::perf::Cost;
use flui_testing::scenario::{TestWindow, Tester};
use flui_view::{RebuildHandle, RebuildReason, Signal};
use flui_widgets::prelude::*;
use flui_widgets::{Column, SizedBox};

use super::{Bench, baseline, counter, work};

const SCREENS: usize = 3;
const CELLS_PER_SCREEN: usize = 200;
const READERS: u64 = (SCREENS * CELLS_PER_SCREEN) as u64;

/// The changes each window measures, alternating between two values.
const CHANGES: u32 = 4;

fn cell(v: u32) -> SizedBox {
    SizedBox::square(1.0 + f64::from(v % 7))
}

/// A cell that reads the setting through its signal.
#[derive(Clone, Debug, StatelessView)]
struct SignalCell {
    unit: Signal<u32>,
}

impl StatelessView for SignalCell {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        cell(self.unit.get(ctx))
    }
}

/// Three screens of cells that read one signal; the screens read nothing.
#[derive(Clone, Debug, StatelessView)]
struct SignalScreens {
    unit: Signal<u32>,
}

impl StatelessView for SignalScreens {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Column::new(
            (0..SCREENS)
                .map(|_| {
                    Column::new(
                        (0..CELLS_PER_SCREEN)
                            .map(|_| SignalCell { unit: self.unit }.boxed())
                            .collect::<Vec<_>>(),
                    )
                    .boxed()
                })
                .collect::<Vec<_>>(),
        )
    }
}

/// A cell given the setting by its parent.
#[derive(Clone, Debug, StatelessView)]
struct PlainCell {
    v: u32,
}

impl StatelessView for PlainCell {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        cell(self.v)
    }
}

/// The setting kept by the cells' parent, which a change rebuilds through its
/// [`RebuildHandle`].
#[derive(Clone, Default)]
struct ParentSetting {
    value: Rc<RefCell<u32>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

impl ParentSetting {
    fn set(&self, value: u32) {
        *self.value.borrow_mut() = value;
        let handle = self.rebuild.borrow().clone();
        if let Some(handle) = handle {
            handle.schedule(RebuildReason::StateChange);
        }
    }
}

#[derive(Clone, StatefulView)]
struct SetStateScreens {
    setting: ParentSetting,
}

struct SetStateScreensState {
    setting: ParentSetting,
}

impl StatefulView for SetStateScreens {
    type State = SetStateScreensState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.setting.rebuild.replace(Some(ctx.rebuild_handle()));
        SetStateScreensState {
            setting: self.setting.clone(),
        }
    }
}

impl ViewState<SetStateScreens> for SetStateScreensState {
    fn build(&self, _view: &SetStateScreens, _ctx: &dyn BuildContext) -> impl IntoView {
        let v = *self.setting.value.borrow();
        Column::new(
            (0..SCREENS)
                .map(|_| {
                    Column::new(
                        (0..CELLS_PER_SCREEN)
                            .map(|_| PlainCell { v }.boxed())
                            .collect::<Vec<_>>(),
                    )
                    .boxed()
                })
                .collect::<Vec<_>>(),
        )
    }
}

/// `screens` as large as their cells ask, which is taller than the window.
fn unbounded(screens: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(4096.0, 4096.0)).child(screens)
}

/// What [`CHANGES`] changes cost once as many before them grew the buffers they use.
fn changes(mut t: Bench, mut change: impl FnMut(u32)) -> (FrameReport, Cost) {
    let mut each = |t: &mut Bench| {
        for i in 0..CHANGES {
            change(1 + i % 2);
            t.pump();
        }
    };
    each(&mut t);
    let changes = t.measure(each);
    t.finish();
    work(&changes)
}

fn signal_changes() -> (FrameReport, Cost) {
    let mut t = Tester::mount_unobserved(SizedBox::square(1.0), TestWindow::default());
    let unit = t.platform().signals().signal(1u32);
    t.replace_root(unbounded(SignalScreens { unit }));
    let writer = t.platform().writer();
    changes(t, |value| {
        writer
            .write(|ctx| unit.set(ctx, value))
            .expect("the setting is alive");
    })
}

fn set_state_changes() -> (FrameReport, Cost) {
    let setting = ParentSetting::default();
    let screens = SetStateScreens {
        setting: setting.clone(),
    };
    let t = Tester::mount_unobserved(unbounded(screens), TestWindow::default());
    changes(t, |value| setting.set(value))
}

/// A write to a signal of 600 readers and its frame build the 600 cells and their
/// boxes, and cost no more instructions than one `setState` on the cells' parent,
/// which builds the same cells from above (ADR-0549, Targets).
#[test]
fn perf_a_signal_of_600_readers_costs_no_more_than_set_state_on_their_parent() {
    let (signal_work, signal) = signal_changes();
    let (set_state_work, set_state) = set_state_changes();
    let signal_held = baseline::baselines().hold_measured(
        "setting_600_readers_signal",
        &signal_work.counters(),
        &signal,
    );
    let set_state_held = baseline::baselines().hold_measured(
        "setting_600_readers_set_state",
        &set_state_work.counters(),
        &set_state,
    );
    assert_eq!(
        counter(&signal_work, "elements_rebuilt"),
        2 * READERS * u64::from(CHANGES),
        "each write builds its 600 readers and their boxes"
    );
    if let (Some(signal), Some(set_state)) =
        (signal_held.instructions(), set_state_held.instructions())
    {
        assert!(
            signal <= set_state,
            "{CHANGES} writes to a signal of {READERS} readers cost {signal} instructions, \
             {CHANGES} setState calls on their parent {set_state}"
        );
    }
}
