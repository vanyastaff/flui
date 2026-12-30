//! The sound a barrier that must not be dismissed answers a tap with.

use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_view::BoxedView;
use flui_view::prelude::*;

use super::transition_route::TransitionHandle;
use crate::{ExcludeSemantics, GestureDetector};

/// The barrier of a route the user has to answer: a tap on it plays the
/// system's alert, so the tap is heard to be refused (Flutter 3.50.4's
/// `ModalBarrier`, lines 222 to 230).
///
/// Where no alert can be played (a phone, an application without the plugin
/// that provides the sounds) the barrier is left as it is, and a tap
/// recognizer around the navigator still hears a tap on it. Nothing of the
/// tap is published: it does nothing assistive technology could ask for.
#[derive(Clone, StatefulView)]
pub(super) struct RefusedTap {
    pub(super) route: TransitionHandle,
    pub(super) barrier: BoxedView,
}

pub(super) struct RefusedTapState {
    /// The sounds of a system that has an alert.
    alerting: Option<SystemSounds>,
}

impl StatefulView for RefusedTap {
    type State = RefusedTapState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RefusedTapState {
        let sounds = ctx.capability::<SoundCapability>().ok();
        RefusedTapState {
            alerting: sounds.filter(|sounds| sounds.has(SystemSound::Alert)),
        }
    }
}

impl ViewState<RefusedTap> for RefusedTapState {
    fn build(&self, view: &RefusedTap, _ctx: &dyn BuildContext) -> impl IntoView {
        let Some(sounds) = self.alerting.clone() else {
            return view.barrier.clone();
        };
        let route = view.route.clone();
        ExcludeSemantics::new()
            .child(
                GestureDetector::new()
                    .on_tap(move |_ctx| {
                        // A route that popped is leaving, and asks nothing more.
                        if route.is_active() {
                            sounds.play(SystemSound::Alert);
                        }
                    })
                    .child(view.barrier.clone()),
            )
            .boxed()
    }
}
