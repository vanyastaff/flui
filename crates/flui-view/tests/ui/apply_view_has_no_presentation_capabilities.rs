//! ADR-0078: the presentation capabilities are acquired only in `init_state` and
//! `did_change_dependencies`. `ViewState::apply_view` receives a `BuildContext`,
//! which has none.

use flui_view::BoxedView;
use flui_view::prelude::*;

#[derive(Clone)]
struct RebuildInApplyView {
    child: BoxedView,
}

struct RebuildInApplyViewState;

impl StatefulView for RebuildInApplyView {
    type State = RebuildInApplyViewState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RebuildInApplyViewState
    }
}

impl ViewState<RebuildInApplyView> for RebuildInApplyViewState {
    fn apply_view(&mut self, _view: &RebuildInApplyView, ctx: &dyn BuildContext) {
        let _ = ctx.rebuild_handle();
    }

    fn build(&self, view: &RebuildInApplyView, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

fn main() {}
