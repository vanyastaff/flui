//! The sound a barrier that must not be dismissed answers a tap with.

use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_view::BoxedView;
use flui_view::prelude::*;

use crate::{ExcludeSemantics, GestureDetector};

/// The barrier of a route the user has to answer: a tap on it plays the
/// system's alert, so the tap is heard to be refused (Flutter 3.50.4's
/// `ModalBarrier`, lines 222 to 230).
///
/// Silent where the system has no alert, as a phone, or where no plugin
/// provides the sounds. Nothing of it is published: a tap that does nothing
/// is no action to offer.
#[derive(Clone, StatefulView)]
pub(super) struct RefusedTap {
    /// The route is still up. A barrier that is leaving refuses nothing.
    pub(super) is_live: bool,
    pub(super) barrier: BoxedView,
}

pub(super) struct RefusedTapState {
    sounds: Option<SystemSounds>,
}

impl StatefulView for RefusedTap {
    type State = RefusedTapState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RefusedTapState {
        RefusedTapState {
            sounds: ctx.capability::<SoundCapability>().ok(),
        }
    }
}

impl ViewState<RefusedTap> for RefusedTapState {
    fn build(&self, view: &RefusedTap, _ctx: &dyn BuildContext) -> impl IntoView {
        let sounds = self.sounds.clone().filter(|_| view.is_live);
        ExcludeSemantics::new().child(
            GestureDetector::new()
                .on_tap(move |_ctx| {
                    if let Some(sounds) = &sounds {
                        sounds.play(SystemSound::Alert);
                    }
                })
                .child(view.barrier.clone()),
        )
    }
}
