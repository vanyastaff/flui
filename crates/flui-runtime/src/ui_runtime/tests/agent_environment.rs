//! `window.environment` as the agent serves it (ADR-0403 §6): the platform whose conventions the
//! presentation follows, the preferences its host observed, and the motion and text sizing its
//! root made of them.

use flui_animation::MotionOverride;
use flui_foundation::geometry::EdgeInsets;
use flui_platform::{
    HourCycle, MotionPreference, RegionalFormats, ScrollBarPreferences, SrgbColor,
    SystemPreferences, TargetPlatform, TextWeightPreference, Weekday,
};
use flui_protocol::geometry::LogicalInsets;
use flui_protocol::input_recording as wire;
use flui_protocol::method;
use flui_protocol::native_recording::{
    Motion, Regional, ScrollBarVisibility, ScrollTrackClick, TextWeight,
};
use flui_protocol::session::{Platform, WindowParams};
use flui_protocol::window::{Environment, MotionPolicy, TextSizing};

use super::agent_semantics::{answer, counter};
use super::*;

/// A runtime whose presentation follows `platform`, one frame in.
fn following(platform: TargetPlatform) -> UiRuntime {
    let ui_runtime = UiRuntime::try_new(
        test_window().with_platform(platform),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let _presses = counter(&ui_runtime, None);
    ui_runtime
}

/// What the agent answers for the runtime's window.
fn environment(ui_runtime: &UiRuntime) -> Environment {
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let reply = window
        .call::<method::WindowEnvironment>(WindowParams::new(window.id()))
        .expect("the inbox has room");
    let environment = answer(ui_runtime, reply).expect("the environment is served");
    assert_eq!(environment.window, window.id());
    environment
}

#[test]
fn an_environment_names_the_platform_the_presentation_follows() {
    let table = [
        (TargetPlatform::Android, Platform::Android),
        (TargetPlatform::iOS, Platform::Ios),
        (TargetPlatform::Linux, Platform::Linux),
        (TargetPlatform::MacOS, Platform::Macos),
        (TargetPlatform::Windows, Platform::Windows),
        (TargetPlatform::Fuchsia, Platform::Fuchsia),
        (TargetPlatform::Unknown, Platform::Neutral),
    ];
    for (platform, named) in table {
        let environment = environment(&following(platform));
        assert_eq!(environment.platform, Some(named), "{platform:?}");
    }
}

/// A preference nobody observed is absent, whether the host delivered no snapshot or one without
/// it: an answer of the default the root falls back to would say the user had chosen it. Fails if
/// the read takes its preferences from the root media query.
#[test]
fn an_unobserved_preference_is_absent_from_a_windows_environment() {
    let unobserved = |environment: &Environment| {
        let Environment {
            motion_preference,
            text_scale,
            text_weight,
            locales,
            omitted_locales,
            regional,
            accent_color,
            scroll_bar_visibility,
            scroll_track_click,
            ..
        } = environment;
        motion_preference.is_none()
            && text_scale.is_none()
            && text_weight.is_none()
            && locales.is_none()
            && *omitted_locales == 0
            && regional.is_none()
            && accent_color.is_none()
            && scroll_bar_visibility.is_none()
            && scroll_track_click.is_none()
    };
    let ui_runtime = following(TargetPlatform::Unknown);
    let without_a_snapshot = environment(&ui_runtime);
    assert!(unobserved(&without_a_snapshot), "{without_a_snapshot:?}");
    assert_eq!(without_a_snapshot.high_contrast, None);

    ui_runtime
        .probe()
        .apply_system_preferences(SystemPreferences::default().with_high_contrast(false));
    let with_one = environment(&ui_runtime);
    assert!(unobserved(&with_one), "{with_one:?}");
    assert_eq!(
        with_one.high_contrast,
        Some(false),
        "observed off is not unobserved"
    );
}

/// The motion and the text sizing a window's widgets read are the root's: the application's
/// override over the user's preference, and the policy in place, not the scale it came from.
#[test]
fn a_windows_environment_answers_the_roots_motion_and_sizing() {
    let ui_runtime = following(TargetPlatform::Unknown);
    let before = environment(&ui_runtime);
    assert_eq!(
        (before.motion, before.text_sizing),
        (MotionPolicy::Full, TextSizing::Linear { factor: 1.0 })
    );

    ui_runtime.probe().apply_system_preferences(
        SystemPreferences::default()
            .with_motion(MotionPreference::Reduce)
            .with_text_scale(1.5)
            .expect("a scale the system offers"),
    );
    let followed = environment(&ui_runtime);
    assert_eq!(
        (followed.motion, followed.text_sizing),
        (MotionPolicy::Reduce, TextSizing::Linear { factor: 1.5 })
    );

    ui_runtime.set_motion_override(MotionOverride::Full);
    let (_, admission) = flui_painting::TextSizing::captured();
    assert!(
        ui_runtime
            .install_captured_text_sizing_for(ui_runtime.presentation_id(), admission.source())
    );
    let decided = environment(&ui_runtime);
    assert_eq!(
        (decided.motion, decided.text_sizing),
        (MotionPolicy::Full, TextSizing::Exact)
    );
    assert_eq!(
        (decided.motion_preference, decided.text_scale),
        (Some(Motion::Reduce), Some(1.5)),
        "what the host observed stands beside what the application made of it"
    );
}

/// Every preference a host can observe and all that the root holds stand in one answer, each under its
/// own name, and a preference the host withdraws is gone from the next. The answer is compared whole:
/// a field filled from another one, or left out, fails it.
#[test]
fn a_windows_environment_answers_every_preference_until_it_is_withdrawn() {
    let ui_runtime = following(TargetPlatform::MacOS);
    ui_runtime
        .media_query_for(ui_runtime.presentation_id())
        .expect("the runtime hosts its primary presentation")
        .update(|data| {
            data.platform_brightness = flui_platform::Brightness::Dark;
            data.view_insets = EdgeInsets::new(1.0, 2.0, 3.0, 4.0);
            data.system_gesture_insets = EdgeInsets::new(5.0, 6.0, 7.0, 8.0);
        });
    let still_observed = SystemPreferences::default()
        .with_high_contrast(true)
        .with_locales(["de-CH", "fr"].map(|tag| tag.parse().expect("a language tag")))
        .with_regional(
            RegionalFormats::default()
                .with_first_weekday(Weekday::Monday)
                .with_hour_cycle(HourCycle::H23),
        )
        .with_scroll_bars(
            ScrollBarPreferences::default()
                .with_visibility(flui_platform::ScrollBarVisibility::Always)
                .with_track_click(flui_platform::ScrollTrackClick::JumpToSpot),
        );
    ui_runtime.probe().apply_system_preferences(
        still_observed
            .clone()
            .with_motion(MotionPreference::Reduce)
            .with_text_scale(1.5)
            .expect("a scale the system offers")
            .with_text_weight(TextWeightPreference::Bold)
            .with_accent_color(Some(SrgbColor::from_rgba8(255, 0, 51, 255))),
    );

    let window = environment(&ui_runtime).window;
    let mut expected = Environment::new(window, wire::Brightness::Dark);
    expected.platform = Some(Platform::Macos);
    expected.high_contrast = Some(true);
    expected.motion_preference = Some(Motion::Reduce);
    expected.text_scale = Some(1.5);
    expected.text_weight = Some(TextWeight::Bold);
    expected.locales = Some(vec!["de-CH".to_owned(), "fr".to_owned()]);
    expected.regional = Some(Box::new(Regional {
        first_weekday: Some("mon".to_owned()),
        hour_cycle: Some("h23".to_owned()),
        ..Regional::default()
    }));
    expected.accent_color = Some([1.0, 0.0, 0.2, 1.0]);
    expected.scroll_bar_visibility = Some(ScrollBarVisibility::Always);
    expected.scroll_track_click = Some(ScrollTrackClick::JumpToSpot);
    expected.motion = MotionPolicy::Reduce;
    expected.text_sizing = TextSizing::Linear { factor: 1.5 };
    expected.view_insets = LogicalInsets::new(1.0, 2.0, 3.0, 4.0);
    expected.system_gesture_insets = LogicalInsets::new(5.0, 6.0, 7.0, 8.0);
    assert_eq!(environment(&ui_runtime), expected);

    ui_runtime.probe().apply_system_preferences(still_observed);
    expected.motion_preference = None;
    expected.text_scale = None;
    expected.text_weight = None;
    expected.accent_color = None;
    expected.motion = MotionPolicy::Full;
    expected.text_sizing = TextSizing::Linear { factor: 1.0 };
    assert_eq!(environment(&ui_runtime), expected);
}
