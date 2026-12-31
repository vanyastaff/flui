//! What a control answers a press with besides its look: the click and the
//! vibration of the platform whose conventions it follows.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_interaction::haptics::HapticsHandle;
use flui_platform::haptics::{HapticRequest, HapticTiming};
use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_platform::{HapticFeedback, TargetPlatform};
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_view::{BoxedView, HapticsMode, InheritedView, impl_inherited_view};

/// The sound and the haptic a platform's own controls answer a press with
/// (the Flutter counterpart is `Feedback`, 3.50.4 `widgets/feedback.dart`).
///
/// | Convention | [`tap`](Self::tap) | [`long_press`](Self::long_press) |
/// |---|---|---|
/// | Android | the system's click | a vibration |
/// | iOS | nothing | the system's click and a heavy impact |
/// | every other | nothing | nothing |
///
/// It answers the press, not what the press did: a control calls it from its
/// handler, before it runs what the application gave it. It takes the feedback
/// in `create_state` and [updates](Self::update) it in
/// `did_change_dependencies`, since the feedback follows the
/// [`PlatformConvention`], the [`PressFeedbackMode`] and the [`HapticsMode`]
/// around the control. The user's own settings hold: Android plays no click
/// with "touch sounds" off, and vibrates only where touch feedback is on.
///
/// The click needs a provider of [`SoundCapability`], which the `flui-system`
/// plugin brings; without one, and where the system has no such sound, no
/// click is heard.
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
///         self.feedback.update(ctx);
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
pub struct PressFeedback(Option<Rc<PhoneFeedback>>);

/// The feedback of a phone; a desktop's control keeps none.
#[derive(Debug)]
struct PhoneFeedback {
    platform: TargetPlatform,
    /// Whether haptics were on around the control when it took `haptics`.
    haptics_on: bool,
    sounds: Option<SystemSounds>,
    haptics: Option<HapticsHandle>,
}

impl PressFeedback {
    /// The feedback of the platform whose conventions hold around `ctx`.
    #[must_use]
    pub fn of(ctx: &dyn LifecycleContext) -> Self {
        let mut feedback = Self::default();
        feedback.update(ctx);
        feedback
    }

    /// Follow what changed around `ctx`. Nothing is taken again while the
    /// platform and the switches around the control are what they were.
    pub fn update(&mut self, ctx: &dyn LifecycleContext) {
        let platform = PlatformConvention::of(ctx);
        let phone = matches!(platform, TargetPlatform::Android | TargetPlatform::iOS);
        if !phone || !PressFeedbackMode::is_enabled(ctx) {
            self.0 = None;
            return;
        }
        let haptics_on = HapticsMode::is_enabled(ctx);
        let kept = self.0.as_deref();
        if !kept.is_some_and(|kept| kept.platform == platform && kept.haptics_on == haptics_on) {
            self.0 = Some(Rc::new(PhoneFeedback {
                platform,
                haptics_on,
                sounds: ctx.capability::<SoundCapability>().ok(),
                haptics: ctx.haptics(),
            }));
        }
    }

    /// Answer a tap, or the key or the assistive action that stands for one.
    pub fn tap(&self) {
        if let Some(phone) = &self.0
            && phone.platform == TargetPlatform::Android
        {
            phone.click();
        }
    }

    /// Answer a long press.
    pub fn long_press(&self) {
        let Some(phone) = &self.0 else {
            return;
        };
        let haptic = if phone.platform == TargetPlatform::iOS {
            phone.click();
            HapticFeedback::HeavyImpact
        } else {
            HapticFeedback::Vibrate
        };
        if let Some(haptics) = &phone.haptics {
            // A suppressed haptic is no failure of the press.
            let _ = haptics.perform(haptic, HapticRequest::new(HapticTiming::Immediate));
        }
    }
}

impl PhoneFeedback {
    fn click(&self) {
        if let Some(sounds) = &self.sounds {
            sounds.play(SystemSound::Click);
        }
    }
}

/// Switches the [`PressFeedback`] of the controls in its subtree off (or
/// leaves it on), for one that gives its own.
///
/// Nesting composes as an AND, as [`HapticsMode`]'s does: a mode inside a
/// disabled one cannot switch the feedback back on. It stands for the
/// `enableFeedback` Flutter gives each control and each style.
///
/// ```
/// use flui_view::BoxedView;
/// use flui_widgets::PressFeedbackMode;
///
/// # fn quiet(keypad: BoxedView) -> PressFeedbackMode {
/// PressFeedbackMode::new(keypad).enabled(false)
/// # }
/// ```
#[derive(Clone, StatelessView)]
pub struct PressFeedbackMode {
    child: BoxedView,
    enabled: bool,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for PressFeedbackMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PressFeedbackMode")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl PressFeedbackMode {
    /// A switch around `child`, on by default.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: BoxedView::new(child.into_view()),
            enabled: true,
            site: CreationSite::here(),
        }
    }

    /// This switch set to `enabled`.
    #[must_use]
    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    /// Depend on whether the enclosing switches leave the feedback on; `true`
    /// without one.
    #[must_use]
    pub fn is_enabled(ctx: &(impl BuildContext + ?Sized)) -> bool {
        ctx.depend_on::<PressFeedbackScope, _>(|scope| scope.enabled)
            .unwrap_or(true)
    }
}

impl StatelessView for PressFeedbackMode {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        PressFeedbackScope {
            enabled: Self::is_enabled(ctx) && self.enabled,
            child: self.child.clone(),
        }
    }
}

/// The effective switch, published to the subtree.
#[derive(Clone)]
struct PressFeedbackScope {
    enabled: bool,
    child: BoxedView,
}

impl InheritedView for PressFeedbackScope {
    type Data = bool;

    fn data(&self) -> &bool {
        &self.enabled
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.enabled != old.enabled
    }
}

impl_inherited_view!(PressFeedbackScope);
