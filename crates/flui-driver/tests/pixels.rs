//! Pixels: the metric, baselines and their files, masks, stable captures and predicates.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use flui_driver::pixels::metric::{self, MAX_YIQ_DELTA};
use flui_driver::pixels::{
    BaselineOptions, BaselineStatus, Baselines, Capture, CaptureSource, DeviceRect, Image,
    MASK_COLOR, Tolerance, UpdateMode,
};
use flui_driver::protocol::framing::{BlobId, Frame};
use flui_driver::protocol::geometry::{LogicalPoint, LogicalRect};
use flui_driver::protocol::method::{self, Method as _};
use flui_driver::protocol::tree::Rect;
use flui_driver::protocol::window::{Pixels, Screenshot, ScreenshotParams};
use flui_driver::testing::{Reply, ScriptedAgent, ScriptedLane};
use flui_driver::{Awaited, Driver, Error, Isolation, Launch, Locator, TextMatch};

use serde_json::json;

use crate::fixtures::{Counter, Probe};

const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn image(width: u32, height: u32, color: [u8; 4]) -> Image {
    Image::filled(width, height, color).expect("an image")
}

fn capture_of(image: Image) -> Capture {
    Capture::new(image, CaptureSource::Os, "scripted", 1.0)
}

#[test]
fn the_metric_measures_pixelmatchs_yiq_distance() {
    struct Case {
        name: &'static str,
        first: [u8; 4],
        second: [u8; 4],
        delta: f64,
    }
    // Each distance worked out from pixelmatch's formula by hand: blend over white by alpha,
    // then 0.5053 y² + 0.299 i² + 0.1957 q², negative when the first pixel is brighter.
    let cases = [
        Case {
            name: "the same pixel",
            first: [12, 34, 56, 255],
            second: [12, 34, 56, 255],
            delta: 0.0,
        },
        Case {
            name: "black against white: all brightness, no hue",
            first: BLACK,
            second: WHITE,
            delta: 0.5053 * 255.000_002_55_f64.powi(2),
        },
        Case {
            name: "white against black is the same distance, signed brighter-first",
            first: WHITE,
            second: BLACK,
            delta: -0.5053 * 255.000_002_55_f64.powi(2),
        },
        Case {
            name: "a transparent pixel is white",
            first: [0, 0, 0, 0],
            second: WHITE,
            delta: 0.0,
        },
        Case {
            name: "pure red against pure blue",
            first: [255, 0, 0, 255],
            second: [0, 0, 255, 255],
            delta: {
                let y = 255.0 * (0.298_895_31 - 0.114_482_23);
                let i = 255.0 * (0.595_977_99 + 0.321_801_89);
                let q = 255.0 * (0.211_470_17 - 0.311_146_94);
                -(0.5053 * y * y + 0.299 * i * i + 0.1957 * q * q)
            },
        },
    ];
    for case in cases {
        let delta = metric::color_delta(case.first, case.second);
        assert!(
            (delta - case.delta).abs() < 1e-6,
            "{}: {delta} against {}",
            case.name,
            case.delta
        );
    }
    // pixelmatch's normalizing constant bounds every distance; the largest is near it.
    let mut largest = 0.0_f64;
    for first in [
        BLACK,
        WHITE,
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
    ] {
        for second in [
            BLACK,
            WHITE,
            [255, 0, 255, 255],
            [255, 255, 0, 255],
            [0, 255, 255, 255],
        ] {
            largest = largest.max(metric::color_delta(first, second).abs());
        }
    }
    assert!(largest <= MAX_YIQ_DELTA, "{largest}");
    assert!(largest > 0.9 * MAX_YIQ_DELTA, "{largest}");
}

#[test]
fn the_metric_matches_pixelmatch_5_worked_by_hand() {
    // pixelmatch 5's `colorDelta`, from its published source: blend a translucent pixel over
    // white (`255 + (c - 255) * a`), then
    //   y = r*0.29889531 + g*0.58662247 + b*0.11448223
    //   i = r*0.59597799 - g*0.27417610 - b*0.32180189
    //   q = r*0.21147017 - g*0.52261711 + b*0.31114694
    //   delta = 0.5053*y^2 + 0.299*i^2 + 0.1957*q^2, negative when the first pixel is brighter.
    // The y coefficients add to 1.00000001, the i and q ones to 0, so a grey differs by y alone.
    //
    // Black against grey 30: y = -30 * 1.00000001 = -30.0000003, i = q = 0;
    //   delta = 0.5053 * 900.000018 = 454.770009.
    // Black at alpha 128 against white: it blends to 255 - 255*128/255 = 127, so
    //   y = (127 - 255) * 1.00000001 = -128.00000128; delta = 0.5053 * 16384.000328 = 8278.835366.
    // Red against white: y = 255*0.29889531 - 255.00000255 = 76.21830405 - 255.00000255
    //   = -178.7816985, i = 255*0.59597799 = 151.97438745, q = 255*0.21147017 = 53.92489335;
    //   y^2 = 31962.895718, i^2 = 23096.214441, q^2 = 2907.894123;
    //   delta = 16150.851206 + 6905.768118 + 569.074880 = 23625.694204.
    for (first, second, expected) in [
        (BLACK, [30, 30, 30, 255], 454.770_009),
        ([0, 0, 0, 128], WHITE, 8_278.835_366),
        ([255, 0, 0, 255], WHITE, 23_625.694_204),
        (WHITE, [255, 0, 0, 255], -23_625.694_204),
    ] {
        let delta = metric::color_delta(first, second);
        assert!(
            (delta - expected).abs() < 0.01,
            "{first:?} against {second:?}: {delta}, by hand {expected}"
        );
    }
}

#[test]
fn an_image_too_large_to_count_is_refused() {
    for (width, height) in [(1 << 31, 1 << 31), (u32::MAX, u32::MAX)] {
        let refused = Image::filled(width, height, WHITE).expect_err("no such image");
        assert!(
            matches!(refused, Error::InvalidArgument { .. }),
            "{refused:?}"
        );
        let refused = Image::try_new(width, height, Vec::new()).expect_err("no such image");
        assert!(
            matches!(refused, Error::InvalidArgument { .. }),
            "{refused:?}"
        );
    }
}

#[test]
fn the_threshold_lets_close_colours_pass_and_far_ones_fail() {
    let base = image(4, 4, BLACK);
    // At the default threshold 0.1 two greys pass while 0.5053 y² stays under 35215 * 0.01.
    let near = image(4, 4, [20, 20, 20, 255]);
    let far = image(4, 4, [30, 30, 30, 255]);
    let tolerance = Tolerance::default();
    let difference = metric::compare(&base, &near, &tolerance).expect("one size");
    assert_eq!(difference.differing, 0, "20 grey levels: {difference}");
    let difference = metric::compare(&base, &far, &tolerance).expect("one size");
    assert_eq!(difference.differing, 16, "30 grey levels: {difference}");
    assert!(!difference.within(&tolerance));
    assert!(difference.within(&Tolerance::default().max_diff_pixels(16)));
    assert!(difference.within(&Tolerance::default().max_diff_pixels(0).max_diff_ratio(1.0)));
    assert!(!difference.within(&Tolerance::default().max_diff_ratio(0.5)));
    let exact = metric::compare(&base, &near, &Tolerance::exact()).expect("one size");
    assert_eq!(
        exact.differing, 16,
        "threshold 0 passes nothing but equal pixels"
    );
    assert_eq!(exact.diff.pixel(0, 0), Some(metric::DIFF_COLOR));
    let refused = metric::compare(&base, &image(4, 5, BLACK), &tolerance)
        .expect_err("images of two sizes are not compared");
    assert!(
        matches!(refused, Error::InvalidArgument { .. }),
        "{refused:?}"
    );
    let refused = metric::compare(&base, &near, &Tolerance::default().threshold(1.5))
        .expect_err("a threshold past 1");
    assert!(
        matches!(refused, Error::InvalidArgument { .. }),
        "{refused:?}"
    );
}

/// A dark square on white whose edge pixels are a softer grey in one image and a harder one in
/// the other: anti-aliasing.
fn soft_edge(edge: u8) -> Image {
    let mut image = image(9, 9, WHITE);
    image.fill(DeviceRect::new(3, 3, 3, 3), BLACK);
    for (x, y) in [(2, 4), (6, 4), (4, 2), (4, 6)] {
        image.set_pixel(x, y, [edge, edge, edge, 255]);
    }
    image
}

#[test]
fn anti_aliased_pixels_count_unless_the_tolerance_excuses_them() {
    let one = soft_edge(120);
    let other = soft_edge(200);
    let counted = metric::compare(&one, &other, &Tolerance::default()).expect("one size");
    assert_eq!(counted.differing, 4, "{counted}");
    let excused = metric::compare(
        &one,
        &other,
        &Tolerance::default().ignore_antialiasing(true),
    )
    .expect("one size");
    assert_eq!(
        (excused.differing, excused.antialiased),
        (0, 4),
        "{excused}"
    );
    assert_eq!(excused.diff.pixel(2, 4), Some(metric::ANTIALIASED_COLOR));
    // A pixel changed in the middle of a flat area is no anti-aliasing.
    let mut spot = image(9, 9, WHITE);
    spot.set_pixel(1, 1, BLACK);
    let flat = metric::compare(
        &image(9, 9, WHITE),
        &spot,
        &Tolerance::default().ignore_antialiasing(true),
    )
    .expect("one size");
    assert_eq!((flat.differing, flat.antialiased), (1, 0), "{flat}");
}

#[test]
fn a_logical_region_covers_every_device_pixel_it_touches() {
    let rect =
        DeviceRect::of_logical(LogicalRect::new(1.25, 0.5, 2.0, 1.0), 2.0).expect("a region");
    assert_eq!(rect, DeviceRect::new(2, 1, 5, 2));
    let left_of = DeviceRect::of_logical(LogicalRect::new(-3.0, 0.0, 4.0, 1.0), 1.0).expect("cut");
    assert_eq!(left_of, DeviceRect::new(0, 0, 1, 1));
    for (rect, scale) in [
        (LogicalRect::new(f64::NAN, 0.0, 1.0, 1.0), 1.0),
        (LogicalRect::new(0.0, 0.0, -1.0, 1.0), 1.0),
        (LogicalRect::new(0.0, 0.0, 1.0, 1.0), 0.0),
        (LogicalRect::new(0.0, 0.0, 1e300, 1.0), 1.0),
    ] {
        let refused = DeviceRect::of_logical(rect, scale).expect_err("no device pixels");
        assert!(
            matches!(refused, Error::InvalidArgument { .. }),
            "{refused:?}"
        );
    }
    assert!(
        Image::try_new(2, 2, vec![0; 15]).is_err(),
        "a short buffer is refused"
    );
    let mut crop = image(4, 4, WHITE);
    crop.set_pixel(3, 3, BLACK);
    let corner = crop.crop(DeviceRect::new(2, 2, 2, 2)).expect("inside");
    assert_eq!(corner.pixel(1, 1), Some(BLACK));
    assert!(
        crop.crop(DeviceRect::new(3, 3, 2, 2)).is_err(),
        "a region past the image"
    );
}

#[test]
fn the_predicates_check_one_capture_without_a_baseline() {
    let mut drawn = image(10, 10, WHITE);
    drawn.fill(DeviceRect::new(0, 0, 5, 10), [250, 10, 10, 255]);
    let drawn = Capture::new(drawn, CaptureSource::Os, "scripted", 2.0);
    drawn
        .expect_color_at(LogicalPoint::new(1.0, 1.0), [255, 0, 0, 255], 10)
        .expect("red within 10");
    let wrong = drawn
        .expect_color_at(LogicalPoint::new(1.0, 1.0), [255, 0, 0, 255], 5)
        .expect_err("not within 5");
    assert!(matches!(wrong, Error::Expectation { .. }), "{wrong:?}");
    let past = drawn
        .expect_color_at(LogicalPoint::new(5.0, 1.0), WHITE, 0)
        .expect_err("past the capture");
    assert!(matches!(past, Error::OutsideTarget { .. }), "{past:?}");
    drawn
        .expect_uniform(Some(LogicalRect::new(2.5, 0.0, 2.5, 5.0)), 0)
        .expect("the right half is white");
    assert!(
        drawn.expect_uniform(None, 0).is_err(),
        "red and white are not one colour"
    );

    let mut later = drawn.image().clone();
    later.set_pixel(9, 9, BLACK);
    let later = Capture::new(later, CaptureSource::Os, "scripted", 2.0);
    let left = Some(LogicalRect::new(0.0, 0.0, 2.5, 5.0));
    let corner = Some(LogicalRect::new(4.0, 4.0, 1.0, 1.0));
    let exact = Tolerance::exact();
    later
        .expect_same_as(&drawn, left, &exact)
        .expect("the left half is unchanged");
    later
        .expect_differs_from(&drawn, corner, &exact)
        .expect("the corner changed");
    assert!(later.expect_same_as(&drawn, None, &exact).is_err());
    assert!(later.expect_differs_from(&drawn, left, &exact).is_err());
}

#[test]
fn an_update_is_refused_in_ci_and_a_misspelled_one_everywhere() {
    for (setting, ci, mode) in [
        (None, None, Some(UpdateMode::None)),
        (Some(""), Some("true"), Some(UpdateMode::None)),
        (Some("none"), Some("1"), Some(UpdateMode::None)),
        (Some("missing"), None, Some(UpdateMode::Missing)),
        (Some("changed"), Some(""), Some(UpdateMode::Changed)),
        (Some("all"), Some("false"), Some(UpdateMode::All)),
        (Some("all"), Some("0"), Some(UpdateMode::All)),
        (Some("missing"), Some("true"), None),
        (Some("all"), Some("1"), None),
        (Some("everything"), None, None),
    ] {
        let read = UpdateMode::from_setting(setting, ci);
        assert_eq!(
            read.as_ref().ok(),
            mode.as_ref(),
            "{setting:?} with CI={ci:?}: {read:?}"
        );
    }
}

#[test]
fn a_missing_baseline_fails_and_leaves_the_capture_as_new() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let baselines = Baselines::new(dir.path());
    let capture = capture_of(image(6, 4, [10, 120, 200, 255]));
    let comparison = baselines
        .compare("home", &capture, &[], &Tolerance::default())
        .expect("a comparison");
    let BaselineStatus::Missing { new } = &comparison.status else {
        panic!("a missing baseline: {comparison}");
    };
    assert!(!comparison.passed());
    assert!(
        !comparison.baseline.exists(),
        "nothing is written as the baseline"
    );
    assert_eq!(
        new,
        &dir.path()
            .join("home")
            .join(format!("os-scripted-{}.new.png", std::env::consts::OS))
    );
    let written = flui_driver::pixels::read_png(new).expect("the new capture reads back");
    assert_eq!(&written, capture.image());
    let refused = comparison
        .into_result()
        .expect_err("a missing baseline is no pass");
    assert!(matches!(refused, Error::Expectation { .. }), "{refused:?}");
}

#[test]
fn update_modes_write_baselines_and_a_written_one_still_fails() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let first = capture_of(image(6, 4, WHITE));
    let mut moved = image(6, 4, WHITE);
    moved.fill(DeviceRect::new(0, 0, 3, 4), BLACK);
    let second = capture_of(moved);
    let tolerance = Tolerance::default();

    let created = Baselines::new(dir.path())
        .update(UpdateMode::Missing)
        .compare("panel", &first, &[], &tolerance)
        .expect("a comparison");
    assert_eq!(created.status, BaselineStatus::Written { replaced: false });
    assert!(!created.passed(), "a run that only created baselines fails");
    assert!(created.baseline.exists());

    let matched = Baselines::new(dir.path())
        .compare("panel", &first, &[], &tolerance)
        .expect("a comparison");
    assert_eq!(matched.status, BaselineStatus::Matched { differing: 0 });

    // `missing` leaves a differing baseline alone.
    let kept = Baselines::new(dir.path())
        .update(UpdateMode::Missing)
        .compare("panel", &second, &[], &tolerance)
        .expect("a comparison");
    let BaselineStatus::Differs {
        differing,
        new,
        diff,
        ..
    } = &kept.status
    else {
        panic!("a differing capture: {kept}");
    };
    assert_eq!(*differing, 12);
    assert!(
        new.exists() && diff.exists(),
        "the capture and the diff are left for review"
    );
    let marked = flui_driver::pixels::read_png(diff).expect("the diff reads back");
    assert_eq!(marked.pixel(0, 0), Some(metric::DIFF_COLOR));

    let rewritten = Baselines::new(dir.path())
        .update(UpdateMode::Changed)
        .compare("panel", &second, &[], &tolerance)
        .expect("a comparison");
    assert_eq!(rewritten.status, BaselineStatus::Written { replaced: true });
    assert!(
        !new.exists() && !diff.exists(),
        "a written baseline clears what was left"
    );

    let again = Baselines::new(dir.path())
        .compare("panel", &second, &[], &tolerance)
        .expect("a comparison");
    assert!(again.passed(), "{again}");
    let all = Baselines::new(dir.path())
        .update(UpdateMode::All)
        .compare("panel", &second, &[], &tolerance)
        .expect("a comparison");
    assert_eq!(all.status, BaselineStatus::Written { replaced: true });

    let resized = Baselines::new(dir.path())
        .compare("panel", &capture_of(image(7, 4, WHITE)), &[], &tolerance)
        .expect("a comparison");
    assert!(
        matches!(
            resized.status,
            BaselineStatus::SizeDiffers {
                expected: (6, 4),
                actual: (7, 4),
                ..
            }
        ),
        "{resized}"
    );
    assert!(
        Baselines::new(dir.path())
            .path("../escape", &flui_driver::pixels::BaselineKey::of(&first))
            .is_err()
    );
}

#[test]
fn a_baseline_past_its_bounds_or_not_a_png_is_refused_before_it_is_decoded() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let baselines = Baselines::new(dir.path());
    let capture = capture_of(image(2, 2, WHITE));
    let path = baselines
        .path("broken", &flui_driver::pixels::BaselineKey::of(&capture))
        .expect("a path");
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    std::fs::write(&path, b"not a png").expect("the file");
    let refused = baselines
        .compare("broken", &capture, &[], &Tolerance::default())
        .expect_err("not a PNG");
    assert!(matches!(refused, Error::Unreadable { .. }), "{refused:?}");

    // A PNG whose header declares a surface past the decode bound: refused from its header,
    // before any pixel buffer is made.
    std::fs::write(&path, png_declaring(20_000, 20_000)).expect("the file");
    let refused = baselines
        .compare("broken", &capture, &[], &Tolerance::default())
        .expect_err("past the decode bound");
    let Error::Unreadable { message, .. } = &refused else {
        panic!("{refused:?}");
    };
    assert!(message.contains("20000 x 20000"), "{message}");

    let file = std::fs::File::create(&path).expect("the file");
    file.set_len(flui_driver::pixels::MAX_PNG_FILE_BYTES + 1)
        .expect("a long file");
    let refused = baselines
        .compare("broken", &capture, &[], &Tolerance::default())
        .expect_err("past the file bound");
    assert!(matches!(refused, Error::Unreadable { .. }), "{refused:?}");
}

/// A PNG whose header declares a `width` by `height` RGBA image and whose data is one empty
/// chunk: what a decoder reads before it would allocate the pixels.
fn png_declaring(width: u32, height: u32) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = u32::MAX;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(
            &u32::try_from(data.len())
                .expect("a short chunk")
                .to_be_bytes(),
        );
        let mut typed = kind.to_vec();
        typed.extend_from_slice(data);
        out.extend_from_slice(&typed);
        out.extend_from_slice(&crc32(&typed).to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // Bit depth 8, colour type 6 (RGBA), deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    );
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The counter's window, read without a lane, and where its count's text lies on the surface.
fn counter_with_clock() -> (Driver, Rect) {
    let mut driver = Driver::launch(Launch::headless(|| Counter {
        probe: Probe::default(),
    }))
    .expect("the headless app starts");
    let clock = driver
        .main_window()
        .expect("a window")
        .locate(Locator::default().name_matching(TextMatch::prefix("Count:")))
        .matches()
        .expect("the app answers")
        .matches
        .first()
        .and_then(|found| found.node.surface_rect)
        .expect("the count's bounds");
    (driver, clock)
}

/// A screen that paints the window white with the count's text a new shade at every capture, as
/// a clock that ticks between captures would.
fn ticking_screen(
    clock: Rect,
) -> impl FnMut(&flui_driver::protocol::session::Placement) -> flui_driver::Result<Image> + Send {
    let tick = Arc::new(AtomicU8::new(0));
    move |placement| {
        let width = (placement.size.width * placement.scale).round() as u32;
        let height = (placement.size.height * placement.scale).round() as u32;
        let mut screen = Image::filled(width, height, WHITE)?;
        let shade = tick.fetch_add(40, Ordering::SeqCst);
        screen.fill(
            DeviceRect::new(clock.x as u32, clock.y as u32, clock.width, clock.height),
            [shade, 0, 0, 255],
        );
        Ok(screen)
    }
}

#[test]
fn a_mask_hides_a_changing_clock() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (driver, clock) = counter_with_clock();
    let (lane, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = driver
        .with_lane(lane.screen(ticking_screen(clock)))
        .expect("the lane starts");
    let mut window = driver.main_window().expect("a window");
    let masked = BaselineOptions::new(CaptureSource::Os)
        .mask(Locator::default().name_matching(TextMatch::prefix("Count:")))
        .timeout(Duration::from_secs(1));

    let missing = window
        .expect_baseline(&Baselines::new(dir.path()), "counter", &masked)
        .expect_err("no baseline yet");
    assert!(matches!(missing, Error::Expectation { .. }), "{missing:?}");
    let new = dir
        .path()
        .join("counter")
        .join(format!("os-scripted-{}.new.png", std::env::consts::OS));
    let left = flui_driver::pixels::read_png(&new).expect("the capture is left as new");
    assert_eq!(
        left.pixel(clock.x as u32, clock.y as u32),
        Some(MASK_COLOR),
        "the clock is masked"
    );

    let created = window
        .expect_baseline(
            &Baselines::new(dir.path()).update(UpdateMode::Missing),
            "counter",
            &masked,
        )
        .expect_err("a written baseline is no pass");
    assert!(matches!(created, Error::Expectation { .. }), "{created:?}");
    let matched = window
        .expect_baseline(&Baselines::new(dir.path()), "counter", &masked)
        .expect("the clock moved, and the mask hides it");
    assert!(matched.passed(), "{matched}");

    // Unmasked, the clock that moves on every capture never settles.
    let unmasked = BaselineOptions::new(CaptureSource::Os).timeout(Duration::from_secs(1));
    let never = window
        .expect_baseline(&Baselines::new(dir.path()), "counter", &unmasked)
        .expect_err("a moving clock is never stable");
    assert!(
        matches!(
            never,
            Error::Timeout {
                awaited: Awaited::Host,
                ..
            }
        ),
        "{never:?}"
    );
    let mask_of_nothing =
        BaselineOptions::new(CaptureSource::Os).mask(Locator::named("nothing like it"));
    let refused = window
        .expect_baseline(&Baselines::new(dir.path()), "counter", &mask_of_nothing)
        .expect_err("a mask that matches nothing");
    assert!(matches!(refused, Error::NotFound { .. }), "{refused:?}");
}

#[test]
fn a_window_stable_for_n_frames_passes_and_a_moving_one_names_the_frame() {
    let (driver, clock) = counter_with_clock();
    let (still, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = driver
        .with_lane(
            still.screen(|placement: &flui_driver::protocol::session::Placement| {
                Image::filled(
                    placement.size.width as u32,
                    placement.size.height as u32,
                    WHITE,
                )
            }),
        )
        .expect("the lane starts");
    let capture = driver
        .main_window()
        .expect("a window")
        .expect_stable_for(CaptureSource::Os, 3)
        .expect("a still window");
    assert_eq!(capture.source(), CaptureSource::Os);
    assert_eq!(capture.backend(), "scripted");

    let (driver, _) = counter_with_clock();
    let (moving, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = driver
        .with_lane(moving.screen(ticking_screen(clock)))
        .expect("the lane starts");
    let changed = driver
        .main_window()
        .expect("a window")
        .expect_stable_for(CaptureSource::Os, 3)
        .expect_err("a ticking clock");
    let Error::Expectation { actual, .. } = &changed else {
        panic!("{changed:?}");
    };
    assert!(actual.contains("after 1"), "{actual}");
}

#[test]
fn a_source_the_app_does_not_serve_is_named_as_not_supported() {
    let (mut driver, _) = counter_with_clock();
    let mut window = driver.main_window().expect("a window");
    for source in [CaptureSource::Presented, CaptureSource::Rendered] {
        let refused = window
            .capture(source)
            .expect_err("the headless app captures nothing");
        assert!(refused.is_cannot_verify(), "{refused:?}");
        assert_eq!(
            refused.missing_capability().as_deref(),
            Some(source_method(source))
        );
    }
    let refused = window.capture(CaptureSource::Os).expect_err("no lane");
    assert_eq!(refused.missing_capability().as_deref(), Some("os_capture"));
}

fn source_method(source: CaptureSource) -> &'static str {
    match source {
        CaptureSource::Presented => "window.screenshot",
        _ => "window.rendered_screenshot",
    }
}

/// What an app sends behind a screenshot's answer: rows of RGBA, 8 bits each, from the top.
const ROWS: &str = "image/x-rgba8";

/// What the driver makes of an app that answers `window.screenshot` with a 2 by 1 capture whose
/// blob is number 1 of `announced` bytes of `media`, and sends `followed` behind the answer.
fn captured(
    media: &'static str,
    announced: usize,
    followed: Vec<u8>,
) -> flui_driver::Result<Capture> {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::WindowScreenshot::NAME],
        Box::new(move |name, _| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => Reply::ResultThenBytes {
                result: json!({
                    "source": "presented", "width": 2, "height": 1, "scale": 2.0, "frame": 7,
                    "blob": { "id": 1, "bytes": announced, "media": media },
                }),
                bytes: followed.clone(),
            },
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    driver
        .main_window()
        .expect("a window")
        .capture(CaptureSource::Presented)
}

/// A capture by the app is the rows that follow its answer, with what the answer says of them.
#[test]
fn the_apps_capture_is_the_rows_behind_its_answer() {
    let mut drawn = image(2, 1, WHITE);
    drawn.set_pixel(1, 0, BLACK);
    let rows = drawn.rgba().to_vec();
    let payload = Frame::Payload {
        id: BlobId::new(1),
        bytes: rows.clone(),
    };
    let capture = captured(ROWS, rows.len(), payload.into_runs().concat()).expect("a capture");
    assert_eq!(capture.image(), &drawn);
    assert_eq!(capture.source(), CaptureSource::Presented);
    assert_eq!(capture.backend(), "app");
    assert_eq!(capture.frame_id(), Some(7));
    assert!((capture.scale() - 2.0).abs() < f64::EPSILON);
}

/// What follows the answer is held to it: another payload, a line in its place, another kind of
/// payload and rows of another size are each a broken protocol, and an app that goes before it
/// has sent the payload is gone.
#[test]
fn a_payload_that_is_not_what_the_answer_announced_is_no_capture() {
    let rows = image(2, 1, WHITE).rgba().to_vec();
    let taller = image(2, 2, WHITE).rgba().to_vec();
    let payload = |id: u64, bytes: &[u8]| {
        Frame::Payload {
            id: BlobId::new(id),
            bytes: bytes.to_vec(),
        }
        .into_runs()
        .concat()
    };
    let event = Frame::Line(br#"{"event":"tree_changed","window":"w1"}"#.to_vec())
        .into_runs()
        .concat();
    for (name, media, announced, followed, says) in [
        (
            "another number",
            ROWS,
            rows.len(),
            payload(2, &rows),
            "announced payload 1",
        ),
        (
            "another length",
            ROWS,
            rows.len() + 1,
            payload(1, &rows),
            "announced payload 1",
        ),
        (
            "a line in its place",
            ROWS,
            rows.len(),
            event,
            "announced payload 1",
        ),
        (
            "another kind",
            "image/png",
            rows.len(),
            payload(1, &rows),
            "it is `image/png`, and this driver reads `image/x-rgba8`",
        ),
        (
            "another size",
            ROWS,
            taller.len(),
            payload(1, &taller),
            "a 2 x 1 image holds 8 bytes, not 16",
        ),
    ] {
        let refused = captured(media, announced, followed).expect_err(name);
        assert!(
            matches!(&refused, Error::Protocol { message } if message.contains(says)),
            "{name}: {refused:?}"
        );
    }
    let cut = payload(1, &rows)[..20].to_vec();
    let refused = captured(ROWS, rows.len(), cut).expect_err("the app went first");
    assert!(matches!(refused, Error::Gone { .. }), "{refused:?}");
}

/// A driver of an app whose window shows `drawn` at scale 1 and which captures it itself.
fn capturing(drawn: Image) -> (ScriptedAgent, Driver) {
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::WindowPlacement::NAME,
            method::WindowScreenshot::NAME,
        ],
        Box::new(move |name, _| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            "window.placement" => Reply::Result(json!({
                "window": "w1", "size": { "width": 2.0, "height": 1.0 }, "scale": 1.0,
                "visible": true, "focused": true,
            })),
            _ => Reply::Screenshot(Screenshot::new(
                CaptureSource::Presented,
                drawn.width(),
                drawn.height(),
                1.0,
                Pixels::rgba8(drawn.rgba().to_vec()),
            )),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    (agent, driver)
}

/// A call by the method's type answers with the pixels in its output, and a call by its name with
/// them beside it. Fails if the driver reads them off the connection and lets them go.
#[test]
fn a_capture_called_by_its_method_holds_the_pixels() {
    let mut drawn = image(2, 1, WHITE);
    drawn.set_pixel(1, 0, BLACK);
    let (_agent, mut driver) = capturing(drawn.clone());
    let window = driver.main_window().expect("a window").id();

    let shot = driver
        .call::<method::WindowScreenshot>(ScreenshotParams::new(window))
        .expect("the typed call");
    assert_eq!(shot.pixels.as_rgba8(), drawn.rgba());
    assert_eq!(Image::of_screenshot(shot).expect("an image"), drawn);

    let (answer, payload) = driver
        .call_with_payload(method::WindowScreenshot::NAME, json!({ "window": window }))
        .expect("the call by name");
    assert_eq!(answer["blob"]["id"], 2, "the connection's second payload");
    assert_eq!(payload.as_deref(), Some(drawn.rgba()));
}

/// A stable capture, a window that keeps still and a baseline each work from the app's own pixels,
/// in a session with no OS lane.
#[test]
fn a_baseline_compares_the_apps_own_capture() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let baselines = || Baselines::new(dir.path());
    let options = BaselineOptions::new(CaptureSource::Presented);
    let (_agent, mut driver) = capturing(image(2, 1, WHITE));
    let mut window = driver.main_window().expect("a window");
    let still = window
        .capture_stable(CaptureSource::Presented, Duration::from_secs(1))
        .expect("nothing moves");
    assert_eq!(still.image(), &image(2, 1, WHITE));
    window
        .expect_stable_for(CaptureSource::Presented, 2)
        .expect("nothing moves");
    window
        .expect_baseline(&baselines().update(UpdateMode::Missing), "own", &options)
        .expect_err("a written baseline is no pass");
    window
        .expect_baseline(&baselines(), "own", &options)
        .expect("the same picture matches");

    let (_agent, mut driver) = capturing(image(2, 1, BLACK));
    let differs = driver
        .main_window()
        .expect("a window")
        .expect_baseline(&baselines(), "own", &options)
        .expect_err("another picture does not");
    assert!(matches!(differs, Error::Expectation { .. }), "{differs:?}");
}
