//! The parts types every serialization of a snapshot goes through: taking a
//! value apart and putting it back together gives the same value, every
//! field of it.

use std::time::Duration;

use flui_foundation::geometry::{
    Bounds, DevicePixelRatio, DeviceSize, EdgeInsets, Point, Size, WindowMetrics,
};
use flui_platform::{
    AppTitleBar, Availability, Brightness, CapabilityAbsence, ColorGamut, DisplayColor,
    DisplayDescription, DisplayKey, DisplayRegistry, GesturePreferences, HourCycle,
    KeyboardPlacement, Locale, MeasurementSystem, MotionPreference, NormalGeometry,
    NumberingSystem, RegionOverride, RegionalFormats, ScrollBarPreferences, ScrollBarVisibility,
    ScrollTrackClick, SizeConstraints, SoftKeyboard, SrgbColor, SubpixelOrder, SystemPreferences,
    TextSmoothing, TextWeightPreference, Weekday, WheelPreferences, WheelStep, WindowCapabilities,
    WindowCapability, WindowCommand, WindowExecutionState, WindowExtent, WindowFocus, WindowFrame,
    WindowGeometry, WindowInsets, WindowMaterial, WindowMode, WindowPosition, WindowState,
};

fn preferences_round_trip_through_their_parts() {
    let preferences = SystemPreferences::default()
        .with_text_scale(1.5)
        .expect("in range")
        .with_motion(MotionPreference::Reduce)
        .with_high_contrast(true)
        .with_haptics(false)
        .with_text_weight(TextWeightPreference::Bold)
        .with_text_smoothing(TextSmoothing::Subpixel {
            order: Some(SubpixelOrder::Bgr),
        })
        .with_locales(vec![Locale::en_us()])
        .with_regional(
            RegionalFormats::default()
                .with_first_weekday(Weekday::Saturday)
                .with_hour_cycle(HourCycle::H11)
                .with_measurement(MeasurementSystem::Imperial)
                .with_numbering(NumberingSystem::try_new("arab").expect("valid"))
                .with_region(RegionOverride::try_new("GB").expect("valid"))
                .with_numeric_region(RegionOverride::try_new("US").expect("valid")),
        )
        .with_gestures(
            GesturePreferences::default()
                .with_double_click_interval(Duration::from_millis(400))
                .with_long_press_timeout(Duration::from_millis(500)),
        )
        .with_wheel(
            WheelPreferences::default()
                .with_vertical(WheelStep::Page)
                .with_horizontal_characters(4),
        )
        .with_accent_color(Some(SrgbColor::from_rgba8(0, 120, 215, 255)))
        .with_scroll_bars(
            ScrollBarPreferences::default()
                .with_visibility(ScrollBarVisibility::Always)
                .with_track_click(ScrollTrackClick::JumpToSpot),
        );
    let parts = preferences.clone().into_parts();
    assert_eq!(parts.text_scale, Some(1.5));
    assert_eq!(
        parts.accent_color,
        Some(SrgbColor::from_rgba8(0, 120, 215, 255))
    );
    assert_eq!(
        parts.scroll_bars.track_click,
        Some(ScrollTrackClick::JumpToSpot)
    );
    assert_eq!(parts.try_into_preferences(), Ok(preferences));
}

fn preference_parts_validate_as_the_builder_does() {
    let mut parts = SystemPreferences::default().into_parts();
    parts.text_scale = Some(f64::NAN);
    assert!(
        parts.try_into_preferences().is_err(),
        "a text scale the builder refuses is refused from parts too"
    );
}

fn a_display_round_trips_through_its_parts() {
    let registry = DisplayRegistry::new();
    let id = registry.mint(&DisplayKey::Injected(9)).expect("id");
    let display = DisplayDescription::from_device(
        id,
        "Studio Display",
        Bounds::new(Point::new(-1920, 0), Size::new(5120, 2880)),
        Bounds::new(Point::new(-1920, 40), Size::new(5120, 2840)),
        DevicePixelRatio::try_new(2.0).expect("a positive ratio"),
    )
    .expect("a display with an area")
    .with_primary(true)
    .with_refresh_period(Duration::from_micros(16_667))
    .with_persistent_key("studio")
    .with_color(Ok(DisplayColor::High(
        ColorGamut::DisplayP3,
        Err(CapabilityAbsence::NOT_ON_THIS_DEVICE),
    )))
    .with_subpixels(Ok(Some(SubpixelOrder::Bgr)));
    let (taken, parts) = display.clone().into_parts();
    assert_eq!(taken, id);
    assert_eq!(parts.into_description(id), display);
}

fn a_window_state_round_trips_through_its_parts() {
    let material = WindowCommand::SetMaterial(WindowMaterial::System);
    let mut capabilities = WindowCapabilities::ALL
        .unavailable(&material, CapabilityAbsence::NOT_YET_ON_THIS_HOST)
        .into_parts();
    capabilities.reports_presentation =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE);
    capabilities.reports_keyboard_inset = WindowCapability::NOT_ON_THIS_PLATFORM;
    capabilities.reports_occlusion = WindowCapability::Emulated;
    capabilities.reports_system_gestures =
        WindowCapability::Absent(CapabilityAbsence::NOT_YET_ON_THIS_HOST);
    let capabilities = capabilities.into_capabilities();
    let metrics = WindowMetrics::try_new(
        DeviceSize::new(1600, 1200),
        flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
    )
    .expect("valid");
    let display = DisplayRegistry::new()
        .mint(&DisplayKey::Injected(1))
        .expect("an id");
    let at = |x, y| WindowPosition::try_new(display, Point::new(x, y)).expect("a point");
    let state = WindowState::new(
        WindowGeometry::try_new(Some(at(10.0, 20.0)), Size::new(820.0, 640.0))
            .expect("a finite rectangle"),
        extent(800.0, 600.0),
    )
    .with_display(Some(display))
    .with_mode(WindowMode::Maximized)
    .with_normal_geometry(Some(NormalGeometry::new(
        WindowGeometry::unplaced(extent(400.0, 300.0)).at(Some(at(-600.0, 40.0))),
        extent(380.0, 270.0),
    )))
    .with_visible(true)
    .with_occluded(false)
    .with_focus(WindowFocus::Focused)
    .with_title(Some("Notes".to_owned()))
    .with_constraints(SizeConstraints::new(Some(extent(200.0, 100.0)), None))
    .with_resizable(false)
    .with_frame(WindowFrame::AppTitleBar(AppTitleBar::new()))
    .with_metrics(Some(metrics))
    .with_brightness(Brightness::Dark)
    .with_insets(
        WindowInsets::try_new(
            EdgeInsets::new(24.0, 0.0, 34.0, 0.0),
            SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
                inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
            })
            .expect("a finite keyboard inset"),
            EdgeInsets::new(0.0, 16.0, 20.0, 16.0),
        )
        .expect("finite insets"),
    )
    .with_execution(WindowExecutionState::Suspended)
    .with_hovered(true)
    .with_capabilities(capabilities);
    let parts = state.clone().into_parts();
    assert_eq!(
        parts.capabilities.material,
        WindowCapability::Absent(CapabilityAbsence::NOT_YET_ON_THIS_HOST)
    );
    assert_eq!(
        parts.capabilities.reports_presentation,
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE)
    );
    assert_eq!(
        parts.capabilities.reports_system_gestures,
        WindowCapability::Absent(CapabilityAbsence::NOT_YET_ON_THIS_HOST)
    );
    assert_eq!(
        state.capabilities.reports_keyboard_inset(),
        WindowCapability::NOT_ON_THIS_PLATFORM
    );
    assert_eq!(
        state.capabilities.reports_occlusion(),
        WindowCapability::Emulated
    );
    assert_eq!(parts.capabilities.sets_title, WindowCapability::Native);
    assert_eq!(parts.capabilities.frame_rate_hint, Availability::Native);
    assert_eq!(parts.into_state(), state);
}

/// A window extent of this size.
fn extent(width: f64, height: f64) -> WindowExtent {
    WindowExtent::try_new(Size::new(width, height)).expect("a finite extent")
}

fn parts_leave_the_revision_and_publication_to_the_publishing_window() {
    let first = WindowState::new(WindowGeometry::unplaced(extent(1.0, 1.0)), extent(1.0, 1.0))
        .with_capabilities(
            WindowCapabilities::ALL
                .publish()
                .expect("the process has publications left"),
        );
    let published = first
        .successor(first.clone().with_focus(WindowFocus::Focused))
        .expect("a revision is left");
    let sample = published.clone().into_parts().into_state();
    assert_eq!(sample.revision.get(), 0, "a sample carries no revision");
    let again = published.successor(sample).expect("a revision is left");
    assert_eq!(
        again.revision, published.revision,
        "the sample of a published snapshot is no change to it"
    );
    let hide = WindowCommand::Hide
        .admit(&first.capabilities)
        .expect("the window honours hiding");
    assert_eq!(
        hide.against(&again.capabilities),
        Ok(WindowCommand::Hide),
        "a published snapshot taken apart and published again keeps its publication"
    );
    assert_eq!(
        WindowCommand::Hide.admit(&sample_capabilities(&published)),
        Err(flui_platform::AdmissionError::Unpublished),
        "parts turned into capabilities are no window's publication"
    );
}

/// The capabilities `state`'s parts describe, as a mirror rebuilds them.
fn sample_capabilities(state: &WindowState) -> WindowCapabilities {
    state.capabilities.into_parts().into_capabilities()
}

#[test]
fn parts_table() {
    crate::run_table(
        "parts_table",
        &[
            (
                "preferences_round_trip_through_their_parts",
                preferences_round_trip_through_their_parts as fn(),
            ),
            (
                "preference_parts_validate_as_the_builder_does",
                preference_parts_validate_as_the_builder_does as fn(),
            ),
            (
                "a_display_round_trips_through_its_parts",
                a_display_round_trips_through_its_parts as fn(),
            ),
            (
                "a_window_state_round_trips_through_its_parts",
                a_window_state_round_trips_through_its_parts as fn(),
            ),
            (
                "parts_leave_the_revision_and_publication_to_the_publishing_window",
                parts_leave_the_revision_and_publication_to_the_publishing_window as fn(),
            ),
        ],
    );
}
