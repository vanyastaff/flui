//! The ring a chip, an outlined button, a checkbox and a switch draw around themselves is a
//! border: a whole number of device pixels wide, and where the side's `stroke_align` puts it.

use flui_material::{
    ButtonStyle, Checkbox, CheckboxThemeData, Chip, ChipThemeData, OutlinedButton,
    OutlinedButtonThemeData, Switch, Theme, ThemeData,
};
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
    let mut button = ThemeData::light();
    button.outlined_button_theme = Some(OutlinedButtonThemeData {
        style: Some(ButtonStyle {
            side: Some(WidgetStateProperty::all(Some(side))),
            ..ButtonStyle::default()
        }),
    });
    vec![
        ("chip", Chip::new(Text::new("Chip")).boxed(), chip),
        (
            "button",
            OutlinedButton::new(Text::new("Button"))
                .on_pressed(|_ctx| {})
                .boxed(),
            button,
        ),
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
#[test]
fn a_controls_ring_is_whole_device_pixels_wide() {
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
#[test]
fn a_controls_ring_stands_where_its_side_is_aligned() {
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

/// An outlined button draws the line of its M3 defaults along its stadium: `outline` at rest,
/// `primary` under the keyboard's focus, `onSurface` at 12 % with no handler. The focus ring
/// follows the same shape.
///
/// Red-check:
/// ```diff
/// src/button_style_button.rs
/// -                .side(PaintValue::live(Rc::clone(&self.source), SURFACE_SIDE))
/// ```
#[test]
fn an_outlined_button_draws_its_line_and_its_focus_ring_along_its_shape() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let rings = |t: &mut Tester| {
        let ops = t.frame().draw_list();
        ops.iter()
            .filter_map(|command| match &command.op {
                DrawOp::DRRect { rrects, paint } => {
                    Some((paint.color, command.payload(*rrects).outer))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mount = |button: OutlinedButton| {
        Tester::mount(Theme::new(theme.clone(), Center::new().child(button)))
    };

    let mut t = mount(OutlinedButton::new(Text::new("Cancel")).on_pressed(|_ctx| {}));
    let rest = rings(&mut t);
    assert_eq!(rest.len(), 1, "{rest:?}");
    let (color, shape) = rest[0];
    assert_eq!(color, colors.outline);
    let half = shape.rect.height() / 2.0;
    assert_eq!((shape.top_left.x, shape.bottom_right.y), (half, half));

    t.press_keys(&["Tab"]);
    let ring = theme.focus_ring;
    assert_eq!(
        rings(&mut t),
        [colors.primary, ring.inner, ring.outer].map(|color| (color, shape)),
    );
    t.finish();

    let mut t = mount(OutlinedButton::new(Text::new("Cancel")));
    assert_eq!(
        rings(&mut t),
        [(colors.on_surface.with_opacity(0.12), shape)]
    );
    t.finish();
}
