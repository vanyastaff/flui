//! The system bars and the orientation of the Activity's screen: the record of
//! what the windows ask ([`ActivityScreen`]) written on Android's Java main
//! thread, and the icons of both bars a window's content asks for
//! ([`AndroidSystemChrome`]).
//!
//! With [`InsetsController`] the bars go through `WindowInsetsController`,
//! otherwise through the decor view's system UI visibility, which the floor
//! (API 23) has.

use std::sync::{Arc, Weak};

use android_activity::AndroidApp;
use flui_platform::{PlatformSystemChrome, SystemBar, SystemUiOverlayStyle};
use jni::Env;
use jni::objects::JObject;

use crate::android_sdk::android::app::{Activity, ActivityApi24};
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::view::{
    View, Window, WindowApi29, WindowApi30, WindowInsetsControllerApi30, WindowInsetsTypeApi30,
};
use crate::owner::android::main_thread::{self, PostFailure};
use crate::owner::signal::OwnerSignal;
use crate::version::gate::android::{
    AndroidApi, InsetsController, MultiWindow, NavigationBarContrast,
};
use crate::window::activity_screen::{ActivityScreen, CLEAR, OwedWrite, requested_orientation};

/// `WindowInsetsController.BEHAVIOR_DEFAULT`.
const BEHAVIOR_DEFAULT: i32 = 1;
/// `WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE`.
const BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE: i32 = 2;

/// Have the Java main thread write what `screen` asks, and wake the loop
/// through `signal`, which publishes the window's mode.
pub(super) fn write(
    app: &AndroidApp,
    api: AndroidApi,
    screen: &Arc<ActivityScreen>,
    signal: &Weak<OwnerSignal>,
) {
    let (activity_of, screen, signal) = (app.clone(), Arc::clone(screen), signal.clone());
    main_thread::post(
        app,
        "the Activity's screen",
        move || {
            let written =
                crate::owner::android::activity::with_activity(&activity_of, |env, activity| {
                    bring_up_to_date(env, activity, api, &screen)
                });
            if let Some(signal) = signal.upgrade() {
                let _ = signal.wake();
            }
            written.map_err(|error| error.to_string())
        },
        |failure: PostFailure| {
            tracing::warn!(
                target: "flui_native::android",
                ?failure,
                "the system bars and the orientation were not set as asked"
            );
        },
    );
}

/// Write what `screen` asks and read whether the Activity shares its display.
/// Must run on the Java main thread, which owns the window's attributes.
pub(super) fn bring_up_to_date(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
    api: AndroidApi,
    screen: &ActivityScreen,
) -> jni::errors::Result<()> {
    if api.since::<MultiWindow>().is_some() {
        let shared = env
            .as_cast::<ActivityApi24<'_>>(activity)?
            .is_in_multi_window_mode(env)?;
        screen.found_display_shared(shared);
    }
    let owed = screen.owed();
    if owed.turns() {
        turn(env, activity, owed)?;
    }
    write_bars(env, activity, api, owed)?;
    screen.wrote(owed.asked);
    Ok(())
}

/// Hold the Activity in the orientation asked for, or give it back the one its
/// manifest names.
fn turn(env: &mut Env<'_>, activity: &JObject<'_>, owed: OwedWrite) -> jni::errors::Result<()> {
    let orientation = if let Some(held) = owed.asked.orientation {
        requested_orientation(held)
    } else {
        let name = env
            .as_cast::<Activity<'_>>(activity)?
            .get_component_name(env)?;
        env.as_cast::<Context<'_>>(activity)?
            .get_package_manager(env)?
            .get_activity_info(env, &name, 0)?
            .screen_orientation(env)?
    };
    env.as_cast::<Activity<'_>>(activity)?
        .set_requested_orientation(env, orientation)
}

fn write_bars(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
    api: AndroidApi,
    owed: OwedWrite,
) -> jni::errors::Result<()> {
    let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
    if let Some(color) = owed.asked.navigation_color(api) {
        env.as_cast::<Window<'_>>(&window)?
            .set_navigation_bar_color(env, color)?;
    }
    if owed.asked.clears_status() {
        env.as_cast::<Window<'_>>(&window)?
            .set_status_bar_color(env, CLEAR)?;
    }
    if owed.asked.styles_navigation() && api.since::<NavigationBarContrast>().is_some() {
        env.as_cast::<WindowApi29<'_>>(&window)?
            .set_navigation_bar_contrast_enforced(env, false)?;
    }
    if api.since::<InsetsController>().is_some() {
        let controller = env
            .as_cast::<WindowApi30<'_>>(&window)?
            .get_insets_controller(env)?;
        if !controller.is_null() {
            return control_bars(env, &controller, owed);
        }
    }
    let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
    let decor = env.as_cast::<View<'_>>(&decor)?;
    let current = decor.get_system_ui_visibility(env)?;
    let flags = owed.visibility_flags(current, api);
    if flags != current {
        decor.set_system_ui_visibility(env, flags)?;
    }
    Ok(())
}

/// From API 30, where the controller keeps what it was told.
fn control_bars(
    env: &mut Env<'_>,
    controller: &WindowInsetsControllerApi30<'_>,
    owed: OwedWrite,
) -> jni::errors::Result<()> {
    let (appearance, mask) = owed.asked.appearance();
    if mask != 0 {
        controller.set_system_bars_appearance(env, appearance, mask)?;
    }
    if owed.moves_bars() {
        let bars = WindowInsetsTypeApi30::system_bars(env)?;
        if owed.asked.fullscreen {
            controller.set_system_bars_behavior(env, BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE)?;
            controller.hide(env, bars)?;
        } else {
            controller.show(env, bars)?;
            controller.set_system_bars_behavior(env, BEHAVIOR_DEFAULT)?;
        }
    }
    Ok(())
}

/// `PlatformSystemChrome` for the activity's window.
pub struct AndroidSystemChrome {
    app: AndroidApp,
    api: AndroidApi,
    screen: Arc<ActivityScreen>,
    signal: Weak<OwnerSignal>,
}

impl std::fmt::Debug for AndroidSystemChrome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidSystemChrome")
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

/// The Activity's window styles the bars over it.
impl crate::host::Chrome<crate::owner::android::ActivityRef> for AndroidSystemChrome {
    fn for_window(
        window: &crate::owner::android::ActivityRef,
    ) -> std::rc::Rc<dyn PlatformSystemChrome> {
        std::rc::Rc::new(Self {
            app: window.app.clone(),
            api: window.api,
            screen: Arc::clone(&window.screen),
            signal: window.signal.clone(),
        })
    }
}

impl PlatformSystemChrome for AndroidSystemChrome {
    fn set_overlay_style(&self, bar: SystemBar, style: SystemUiOverlayStyle) {
        if self.screen.ask_icons(bar, style) {
            write(&self.app, self.api, &self.screen, &self.signal);
        }
    }
}
