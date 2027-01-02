//! Hot reload keeps the state: every `build` runs again and every element is updated in place, the
//! `StatefulView` state with what it holds (`Presentation::reassemble`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::common::box_widths;
use flui_protocol::inspect::{InspectLevel, InspectNode};
use flui_protocol::tree::Preorder;
use flui_testing::scenario::Tester;
use flui_widgets::prelude::*;
use flui_widgets::{Center, SizedBox};

/// A stateful box whose side length and build count are observable.
///
/// `creates` counts `create_state` calls specifically — not `build` calls — so
/// the test can distinguish "the state object survived and rebuilt" from "a
/// fresh state object was created and happens to render the same".
#[derive(Clone, StatefulView)]
struct Counter {
    side: Arc<AtomicU32>,
    builds: Arc<AtomicU32>,
    creates: Arc<AtomicU32>,
}

struct CounterState {
    side: Arc<AtomicU32>,
    builds: Arc<AtomicU32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.creates.fetch_add(1, Ordering::Relaxed);
        CounterState {
            side: Arc::clone(&self.side),
            builds: Arc::clone(&self.builds),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.fetch_add(1, Ordering::Relaxed);
        let side = self.side.load(Ordering::Relaxed) as f64;
        SizedBox::square(side)
    }
}

#[test]
pub(crate) fn perform_reassemble_rebuilds_in_place_and_preserves_state() {
    let side = Arc::new(AtomicU32::new(40));
    let builds = Arc::new(AtomicU32::new(0));
    let creates = Arc::new(AtomicU32::new(0));

    let mut t = Tester::mount(Center::new().child(Counter {
        side: Arc::clone(&side),
        builds: Arc::clone(&builds),
        creates: Arc::clone(&creates),
    }));
    assert_eq!(box_widths(&mut t), [40.0]);
    let built = builds.load(Ordering::Relaxed);
    assert_eq!(creates.load(Ordering::Relaxed), 1);
    let mounted = t.inspect_widget_tree(InspectLevel::Summary).nodes;

    // What the state draws changes as new code would change it: nothing asks for a build.
    side.store(140, Ordering::Relaxed);
    t.pump();
    assert_eq!(box_widths(&mut t), [40.0], "no frame sees it by itself");

    t.platform().hot_reload();
    t.pump();
    assert!(
        builds.load(Ordering::Relaxed) > built,
        "every build runs again"
    );
    assert_eq!(box_widths(&mut t), [140.0], "and shows the state as it is");
    assert_eq!(creates.load(Ordering::Relaxed), 1, "the state is kept");
    let ids = |nodes: &Preorder<InspectNode>| {
        nodes.iter().map(|node| node.id.clone()).collect::<Vec<_>>()
    };
    let reloaded = t.inspect_widget_tree(InspectLevel::Summary).nodes;
    assert_eq!(
        ids(&reloaded),
        ids(&mounted),
        "every element is updated in place"
    );
    t.finish();
}
