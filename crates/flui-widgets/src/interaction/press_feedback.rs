//! What a control answers a press with besides its look: the click and the
//! vibration of the platform whose conventions it follows.

use flui_interaction::haptics::HapticsHandle;
use flui_platform::haptics::{HapticRequest, HapticTiming};
use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_platform::{HapticFeedback, TargetPlatform};
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;

/// The sound and the haptic a platform's own controls answer a press with
/// (the Flutter counterpart is `Feedback`, 3.50.4 `widgets/feedback.dart`).
///
/// | Convention | [`tap`](Self::tap) | [`long_press`](Self::long_press) |
/// |---|---|---|
/// | Android | the system's click | a vibration |
/// | iOS | nothing | the system's click and a heavy impact |
/// | every other | nothing | nothing |
///
/// A control takes it in a lifecycle hook and calls it from its handler,
/// before it runs what the application gave it. Take it again in
/// `did_change_dependencies`: it follows the
/// [`PlatformConvention`] and the [`HapticsMode`](flui_view::HapticsMode)
/// around the control. The user's own settings hold: Android plays no click
/// with "touch sounds" off, and vibrates only where touch feedback is on.
///
/// The click needs a provider of [`SoundCapability`], which the `flui-system`
/// plugin brings; without one, and where the system has no such sound, the
/// control is silent.
///
/// ```
/// use flui_view::prelude::*;
/// use flui_widgets::{GestureDetector, PressFeedback, Text};
///
/// #[derive(Clone, StatefulView)]
/// struct Tile;
///
/// struct TileState {
///     feedback: PressFeedback,
/// }
///
/// impl StatefulView for Tile {
///     type State = TileState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> TileState {
///         TileState { feedback: PressFeedback::of(ctx) }
///     }
/// }
///
/// impl ViewState<Tile> for TileState {
///     fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
///         self.feedback = PressFeedback::of(ctx);
///     }
///
///     fn build(&self, _view: &Tile, _ctx: &dyn BuildContext) -> impl IntoView {
///         let feedback = self.feedback.clone();
///         GestureDetector::new()
///             .on_tap(move |_ctx| feedback.tap())
///             .child(Text::new("Open"))
///     }
/// }
/// ```
#[derive(Clone, Debug, Default)]
pub struct PressFeedback {
    tap_click: Option<SystemSounds>,
    long_press_click: Option<SystemSounds>,
    long_press_haptic: Option<(HapticsHandle, HapticFeedback)>,
}

impl PressFeedback {
    /// The feedback of the platform whose conventions hold around `ctx`.
    #[must_use]
    pub fn of(ctx: &dyn LifecycleContext) -> Self {
        let click = || ctx.capability::<SoundCapability>().ok();
        let haptic = |feedback| ctx.haptics().map(|haptics| (haptics, feedback));
        match PlatformConvention::of(ctx) {
            TargetPlatform::Android => Self {
                tap_click: click(),
                long_press_click: None,
                long_press_haptic: haptic(HapticFeedback::Vibrate),
            },
            TargetPlatform::iOS => Self {
                tap_click: None,
                long_press_click: click(),
                long_press_haptic: haptic(HapticFeedback::HeavyImpact),
            },
            _ => Self::default(),
        }
    }

    /// Answer a tap, or the key or the assistive action that stands for one.
    pub fn tap(&self) {
        if let Some(sounds) = &self.tap_click {
            sounds.play(SystemSound::Click);
        }
    }

    /// Answer a long press.
    pub fn long_press(&self) {
        if let Some(sounds) = &self.long_press_click {
            sounds.play(SystemSound::Click);
        }
        if let Some((haptics, feedback)) = &self.long_press_haptic {
            // A suppressed haptic is no failure of the press.
            let _ = haptics.perform(*feedback, HapticRequest::new(HapticTiming::Immediate));
        }
    }
}
