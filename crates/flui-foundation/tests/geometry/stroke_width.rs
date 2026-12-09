//! `resolve_stroke_width`: a border or stroke width is a whole number of device pixels at the
//! ratio it was resolved for, and that number is never a last bit short (ADR-0425 §5).

use flui_foundation::geometry::{DevicePixelRatio, resolve_stroke_width};

/// Each row: an authored width, a ratio and the device pixels it resolves to. A width at or
/// below one device pixel, zero and a width that is not finite take one pixel; a wider one
/// takes the floor.
#[test]
fn a_resolved_stroke_width_is_whole_device_pixels() {
    let rows = [
        (1.0, 1.0, 1.0),
        (1.0, 1.25, 1.0),
        (1.0, 1.5, 1.0),
        (1.0, 1.75, 1.0),
        (1.0, 2.0, 2.0),
        (2.0, 1.25, 2.0),
        (2.0, 1.75, 3.0),
        (3.0, 1.5, 4.0),
        (0.3, 1.5, 1.0),
        (0.0, 1.5, 1.0),
        (-2.0, 1.5, 1.0),
        (f64::NAN, 1.5, 1.0),
        (f64::INFINITY, 1.5, 1.0),
    ];
    for (width, ratio, device) in rows {
        let ratio = DevicePixelRatio::try_new(ratio).expect("a ratio in range");
        let resolved = resolve_stroke_width(width, ratio).get() * ratio.get();
        assert!(
            resolved >= device && resolved - device < 1e-12,
            "width {width} at ratio {}: {resolved} device pixels, wanted {device}",
            ratio.get()
        );
    }
}

/// The value times the ratio is never below the whole number of pixels: at 1.4, `3 / 1.4`
/// times 1.4 is a last bit below three in `f64`, and the engine draws a band thinner than its
/// pixels off the grid.
#[test]
fn a_resolved_stroke_width_is_never_a_last_bit_short() {
    for ratio in [1.1, 1.25, 1.35, 1.4, 1.5, 1.75, 2.25, 2.625, 3.0] {
        let ratio = DevicePixelRatio::try_new(ratio).expect("a ratio in range");
        for width in [0.5, 1.0, 2.0, 3.0, 4.5, 6.0, 7.0] {
            let resolved = resolve_stroke_width(width, ratio).get();
            let device = resolved * ratio.get();
            assert!(
                device >= device.round() && device.round() >= 1.0,
                "width {width} at ratio {}: {device} device pixels",
                ratio.get()
            );
        }
    }
    let bare = 3.0 / 1.4;
    assert!(bare * 1.4 < 3.0, "the case the bump exists for");
}
