//! The ring a chip, a checkbox and a switch draw around themselves is a border: a whole number
//! of device pixels wide, and where the side's `stroke_align` puts it.

use flui_material::{Checkbox, CheckboxThemeData, Chip, ChipThemeData, Switch, Theme, ThemeData};
use flui_sdk::geometry::{DevicePixelRatio, RRect};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Center, Semantics, Text, WidgetStateProperty};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

const RING: Color = Color::rgb(200, 0, 0);

/// The outer and the inner edge of the one ring `control` draws at `ratio`.
fn ring(control: impl IntoView, theme: ThemeData, ratio: f64) -> (RRect, RRect) {
    let ratio = DevicePixelRatio::try_new(ratio).expect("a ratio of a screen");
    let window = TestWindow::new(WindowSpec::new(200, 100).scale(ratio));
    let mut t = Tester::mount_in(
        Theme::new(theme, Center::new().child(control.into_view())),
        window,
    );
    let ops = t.frame().draw_list();
    let mut rings = ops.iter().filter_map(|command| match &command.op {
        DrawOp::DRRect { rrects, .. } => {
            let rrects = command.payload(*rrects);
            Some((rrects.outer, rrects.inner))
        }
        _ => None,
    });
    let ring = rings.next().expect("the control draws its ring");
    assert_eq!(rings.next(), None, "one ring");
    ring
}

/// The themes and the controls whose ring a theme's side names.
fn sided(side: BorderSide) -> Vec<(&'static str, BoxedView, ThemeData)> {
    let mut chip = ThemeData::light();
    chip.chip_theme = Some(ChipThemeData {
        side: Some(side),
        ..ChipThemeData::default()
    });
    let mut checkbox = ThemeData::light();
    checkbox.checkbox_theme = Some(CheckboxThemeData {
        side: Some(WidgetStateProperty::all(Some(side))),
        ..CheckboxThemeData::default()
    });
    vec![
        ("chip", Chip::new(Text::new("Chip")).boxed(), chip),
        (
            "checkbox",
            Semantics::new()
                .label("Agree")
                .child(Checkbox::new(false).on_changed(|_ctx, _next| {}))
                .boxed(),
            checkbox,
        ),
    ]
}

/// The width of each side of a ring, left, top, right, bottom, in device pixels.
fn device_widths((outer, inner): (RRect, RRect), ratio: f64) -> [f64; 4] {
    let (outer, inner) = (outer.rect, inner.rect);
    [
        inner.left() - outer.left(),
        inner.top() - outer.top(),
        outer.right() - inner.right(),
        outer.bottom() - inner.bottom(),
    ]
    .map(|width| width * ratio)
}

#[track_caller]
fn assert_widths(ring: (RRect, RRect), ratio: f64, device: f64, case: &str) {
    for width in device_widths(ring, ratio) {
        assert!(
            (width - device).abs() < 1e-6,
            "{case} at {ratio}: {width} device pixels, not {device}"
        );
    }
}

/// A ring of one logical pixel is one device pixel at 1.25 and at 1.5 on every side, and a
/// switch's of two logical pixels is two at 1.25.
pub fn a_controls_ring_is_whole_device_pixels_wide() {
    for ratio in [1.25, 1.5] {
        for (case, control, theme) in sided(BorderSide::new(RING, 1.0, BorderStyle::Solid)) {
            assert_widths(ring(control, theme, ratio), ratio, 1.0, case);
        }
    }
    let switch = Semantics::new()
        .label("Wi-Fi")
        .child(Switch::new(false).on_changed(|_ctx, _next| {}));
    assert_widths(ring(switch, ThemeData::light(), 1.25), 1.25, 2.0, "switch");
}

/// A side aligned outside stands around the shape an inside one stands in, and one aligned to
/// the edge has half of its width on each side of it.
pub fn a_controls_ring_stands_where_its_side_is_aligned() {
    let side = BorderSide::new(RING, 2.0, BorderStyle::Solid);
    let inside: Vec<_> = sided(side)
        .into_iter()
        .map(|(case, control, theme)| (case, ring(control, theme, 1.0)))
        .collect();
    for (align, out) in [(1.0, 2.0), (0.5, 1.0)] {
        for ((case, control, theme), (_, (shape, _))) in sided(side.with_stroke_align(align))
            .into_iter()
            .zip(inside.clone())
        {
            let (outer, inner) = ring(control, theme, 1.0);
            assert_eq!(
                (outer.rect, inner.rect),
                (shape.rect.expand(out), shape.rect.expand(out - 2.0)),
                "{case}, aligned {align}"
            );
        }
    }
}
