//! `AppConfig` becomes `WindowOptions` without losing a window field, and
//! without choosing the two things only the runner can promise: that the window
//! is visible and when it is revealed.

use flui_app::AppConfig;
use flui_foundation::geometry::{DevicePixelRatio, Point, Size};
use flui_platform::window::os_options::{
    OsWindowOptions, Win32WindowOptions, WindowsCornerPreference,
};
use flui_platform::{
    AppTitleBar, ControlsOffset, DesktopOrigin, DisplayBounds, DisplayDescription, DisplayKey,
    DisplayRegistry, DisplaySnapshot, IconImage, InputLatency, SystemControls, WindowExtent,
    WindowFrame, WindowIcon, WindowMode, WindowOptions, WindowPosition, WindowReveal,
};

fn options(config: &AppConfig) -> WindowOptions {
    config.window_options(None)
}

fn the_title_is_kept() {
    assert_eq!(options(&AppConfig::new().title("Notes")).title, "Notes");
}

/// The icon reaches the options, and an application without one asks for
/// none.
fn the_icon_is_kept() {
    let icon = WindowIcon::from(IconImage::try_new(1, vec![255; 4]).expect("one pixel"));
    assert_eq!(
        options(&AppConfig::new().icon(icon.clone())).icon,
        Some(icon)
    );
    assert_eq!(options(&AppConfig::new()).icon, None);
}

/// An application kept out of captures opens its windows so; no other asks for
/// it.
fn being_kept_out_of_captures_is_kept() {
    let hidden = AppConfig::new().excluded_from_capture(true);
    assert!(options(&hidden).excluded_from_capture);
    assert!(!options(&AppConfig::new()).excluded_from_capture);
}

/// An application on a material opens its windows on it; every other opens
/// opaque ones.
fn the_material_its_windows_open_on_is_kept() {
    use flui_platform::WindowMaterial;

    let clear = AppConfig::new().window_material(WindowMaterial::System);
    assert_eq!(options(&clear).material, WindowMaterial::System);
    assert_eq!(options(&AppConfig::new()).material, WindowMaterial::Opaque);
}

/// A GIF of one red pixel at the top left of `width` by `height` transparent
/// ones.
#[cfg(feature = "images")]
fn one_red_pixel(width: u16, height: u16) -> Vec<u8> {
    let mut gif = b"GIF89a".to_vec();
    gif.extend(width.to_le_bytes());
    gif.extend(height.to_le_bytes());
    // Two colours, red and black, then a frame of one pixel of the first.
    gif.extend([0x80, 0, 0, 255, 0, 0, 0, 0, 0]);
    gif.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0, 0x3B]);
    gif
}

/// A square image file is an icon of one picture, at most as large as one may
/// be; another shape and bytes that are no image say what they are.
#[cfg(feature = "images")]
#[test]
fn an_image_file_is_an_icon_of_one_picture() {
    use flui_app::{WindowIconDecodeError, decode_window_icon};

    let pixel = decode_window_icon(&one_red_pixel(1, 1)).expect("a square image");
    assert_eq!(
        pixel,
        WindowIcon::from(IconImage::try_new(1, vec![255, 0, 0, 255]).expect("one pixel"))
    );

    let large = decode_window_icon(&one_red_pixel(2048, 2048)).expect("a square image");
    assert_eq!(sides(&large), [IconImage::MAX_SIDE]);

    assert_eq!(
        decode_window_icon(&one_red_pixel(2048, 1500)),
        Err(WindowIconDecodeError::NotSquare {
            width: 2048,
            height: 1500
        }),
        "both sides above the largest, so equal once reduced"
    );
    let broken = decode_window_icon(b"no image");
    assert!(
        matches!(broken, Err(WindowIconDecodeError::Decode(_))),
        "{broken:?}"
    );
}

/// The sides of the pictures an icon was given, the smallest first.
#[cfg(feature = "images")]
fn sides(icon: &WindowIcon) -> Vec<u16> {
    icon.images().iter().map(IconImage::side).collect()
}

/// An `.ico` file is an icon of the pictures drawn for it, one of each size.
#[cfg(feature = "images")]
#[test]
fn an_ico_file_is_an_icon_of_its_pictures() {
    use flui_app::decode_window_icon;

    let flui = include_bytes!("../../../assets/brand/flui.ico");
    let icon = decode_window_icon(flui).expect("FLUI's icon");
    assert_eq!(sides(&icon), [16, 24, 32, 48, 64, 128, 256]);

    // The small and the large picture of that file, in one of the test's own.
    let (small, large) = (&flui[118..][..599], &flui[15188..][..14521]);
    let both = decode_window_icon(&ico(&[large, small])).expect("two pictures");
    assert_eq!(both.images(), [icon.at_side(16), icon.at_side(256)]);

    let bitmap = [40; 64];
    let mixed = decode_window_icon(&ico(&[&bitmap, large])).expect("one picture is a PNG");
    assert_eq!(sides(&mixed), [256], "a bitmap is left out");

    let named_twice = decode_window_icon(&ico(&[small, small])).expect("one picture");
    assert_eq!(sides(&named_twice), [16]);
}

/// An `.ico` file without a picture this build reads, and one cut short
/// anywhere, say so.
#[cfg(feature = "images")]
#[test]
fn an_ico_file_without_its_pictures_is_refused() {
    use flui_app::{WindowIconDecodeError, decode_window_icon};

    let bitmaps = ico(&[&[40; 64], &[40; 32]]);
    assert_eq!(
        decode_window_icon(&bitmaps),
        Err(WindowIconDecodeError::NoPng)
    );
    assert_eq!(
        decode_window_icon(&ico(&[])),
        Err(WindowIconDecodeError::NoPng)
    );
    // Past the signature: inside the count, the directory and the pictures.
    for length in 4..bitmaps.len() {
        assert_eq!(
            decode_window_icon(&bitmaps[..length]),
            Err(WindowIconDecodeError::Truncated),
            "the first {length} bytes"
        );
    }
}

/// An `.ico` file of `pictures`, whose sizes the directory leaves unsaid.
#[cfg(feature = "images")]
fn ico(pictures: &[&[u8]]) -> Vec<u8> {
    let mut file = vec![0, 0, 1, 0];
    file.extend(u16::try_from(pictures.len()).expect("few").to_le_bytes());
    let mut offset = 6 + 16 * pictures.len();
    for picture in pictures {
        file.extend([0; 8]);
        for number in [picture.len(), offset] {
            file.extend(u32::try_from(number).expect("small").to_le_bytes());
        }
        offset += picture.len();
    }
    file.extend(pictures.concat());
    file
}

fn the_size_is_kept() {
    assert_eq!(
        options(&AppConfig::new().size(900, 700)).size.get(),
        Size::new(900.0, 700.0)
    );
}

fn the_limits_are_kept() {
    let converted = options(&AppConfig::new().min_size(300, 200).max_size(1600, 1200));
    assert_eq!(
        converted.min_size.map(WindowExtent::get),
        Some(Size::new(300.0, 200.0))
    );
    assert_eq!(
        converted.max_size.map(WindowExtent::get),
        Some(Size::new(1600.0, 1200.0))
    );
}

fn the_frame_flags_are_kept() {
    for frame in [
        WindowFrame::System,
        WindowFrame::None,
        WindowFrame::AppTitleBar(AppTitleBar::new()),
        WindowFrame::AppTitleBar(AppTitleBar::new().with_system_controls(SystemControls::Hidden)),
        WindowFrame::AppTitleBar(
            AppTitleBar::new().with_system_controls(SystemControls::Offset(
                ControlsOffset::try_new(17.0, 9.0).expect("finite offset"),
            )),
        ),
    ] {
        let converted = options(&AppConfig::new().resizable(false).frame(frame));
        assert!(!converted.resizable);
        assert_eq!(converted.frame, frame);
    }
}

/// The configured position lands on the primary display, not on the first one
/// listed, and the options name no position only where there is no display to
/// name.
fn the_position_is_kept() {
    let registry = DisplayRegistry::new();
    let display = |key: u64, primary: bool| {
        let id = registry
            .mint(&DisplayKey::Injected(key))
            .expect("a display id");
        let bounds = DisplayBounds::whole(Size::new(1920.0, 1080.0)).expect("a display's bounds");
        DisplayDescription::new(
            id,
            "Display",
            DesktopOrigin::new(0, 0),
            bounds,
            DevicePixelRatio::ONE,
        )
        .with_primary(primary)
    };
    let side = display(1, false);
    let primary = display(2, true);
    let primary_id = primary.id;
    let displays = DisplaySnapshot::empty()
        .successor(vec![side, primary])
        .expect("a first revision");

    let config = AppConfig::new().position(-1200, 80);
    assert_eq!(
        config.window_options(Some(&displays)).position,
        Some(WindowPosition::try_new(primary_id, Point::new(-1200.0, 80.0)).expect("a position"))
    );
    assert_eq!(config.window_options(None).position, None);
    assert_eq!(
        config
            .window_options(Some(&DisplaySnapshot::empty()))
            .position,
        None
    );
    assert_eq!(
        AppConfig::new().window_options(Some(&displays)).position,
        None
    );
}

fn the_mode_is_kept() {
    for mode in [
        WindowMode::Normal,
        WindowMode::Minimized,
        WindowMode::Maximized,
        WindowMode::Fullscreen,
    ] {
        assert_eq!(options(&AppConfig::new().mode(mode)).mode, mode);
    }
}

fn every_systems_options_are_kept() {
    let os_options = OsWindowOptions::default().windows(
        Win32WindowOptions::default().corner_preference(WindowsCornerPreference::DoNotRound),
    );
    assert_eq!(
        options(&AppConfig::new().os_options(os_options.clone())).os_options,
        os_options
    );
    assert_eq!(
        options(&AppConfig::new()).os_options,
        OsWindowOptions::default()
    );
}

/// The input latency an application asks for reaches the options every
/// window opens with, which the web and Android hosts read.
fn the_input_latency_is_kept() {
    assert_eq!(
        options(&AppConfig::new().input_latency(InputLatency::Low)).input_latency,
        InputLatency::Low
    );
    assert_eq!(
        options(&AppConfig::new()).input_latency,
        InputLatency::Balanced
    );
}

fn visibility_and_reveal_stay_the_options_own() {
    let defaults = WindowOptions::default();
    let converted = options(&AppConfig::new().title("x").mode(WindowMode::Maximized));
    assert_eq!(converted.visible, defaults.visible);
    assert_eq!(converted.reveal, defaults.reveal);
    assert_eq!(
        converted.reveal,
        WindowReveal::AtOpen,
        "only a runner that keeps the promise defers the reveal"
    );
}

#[test]
fn config_to_options_keeps_every_field() {
    crate::run_table(
        "config_to_options_keeps_every_field",
        &[
            ("the_title_is_kept", the_title_is_kept as fn()),
            ("the_icon_is_kept", the_icon_is_kept as fn()),
            (
                "being_kept_out_of_captures_is_kept",
                being_kept_out_of_captures_is_kept as fn(),
            ),
            (
                "the_material_its_windows_open_on_is_kept",
                the_material_its_windows_open_on_is_kept as fn(),
            ),
            ("the_size_is_kept", the_size_is_kept as fn()),
            ("the_limits_are_kept", the_limits_are_kept as fn()),
            ("the_frame_flags_are_kept", the_frame_flags_are_kept as fn()),
            ("the_position_is_kept", the_position_is_kept as fn()),
            ("the_mode_is_kept", the_mode_is_kept as fn()),
            (
                "the_input_latency_is_kept",
                the_input_latency_is_kept as fn(),
            ),
            (
                "every_systems_options_are_kept",
                every_systems_options_are_kept as fn(),
            ),
            (
                "visibility_and_reveal_stay_the_options_own",
                visibility_and_reveal_stay_the_options_own as fn(),
            ),
        ],
    );
}
