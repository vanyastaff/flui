//! `Divider` mounted in a window: the theme cascade reaches the decorated line it composes, not
//! just `resolve_style` computed in isolation.

use flui_material::{Divider, DividerThemeData, Theme, ThemeData};
use flui_objects::RenderContainer;
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::Size;
use flui_sdk::painting::styling::{BorderSide, Color};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A widget-level `.color(...)` override wins over a configured
/// `divider_theme.color` — the standard widget → theme → default cascade.
#[test]
fn widget_color_override_wins_over_the_divider_theme() {
    let mut theme = ThemeData::light();
    theme.divider_theme = Some(DividerThemeData {
        color: Some(Color::rgb(1, 1, 1)),
        ..Default::default()
    });
    let widget_color = Color::rgb(9, 9, 9);

    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(400.0, 400.0))
            .child(Theme::new(theme, Divider::new().color(widget_color))),
        TestWindow::new(WindowSpec::new(400, 400)),
    );

    let line = t
        .frame()
        .read::<Mounted<RenderContainer>, Option<BorderSide>>(&find::root(), |line| {
            line.configuration()
                .decoration()
                .and_then(|decoration| decoration.border)
                .and_then(|border| border.bottom)
        })
        .expect("Divider must compose one decorated line");
    assert_eq!(
        line.map(|side| side.color),
        Some(widget_color),
        "an explicit Divider::color override must win over divider_theme.color"
    );
    t.finish();
}

/// The line is the bottom side of a border on a box as high as the line is thick, as in
/// Flutter, so painting resolves its width to whole device pixels (ADR-0425 §5): a fill of
/// the box would cover one device pixel or two at a fractional ratio, by its offset.
#[test]
fn the_line_is_a_border_side_as_wide_as_the_box_is_high() {
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(400.0, 400.0)).child(Theme::new(
            ThemeData::light(),
            Divider::new().thickness(2.0),
        )),
        TestWindow::new(WindowSpec::new(400, 400)),
    );
    let (side, fill) = t
        .frame()
        .read::<Mounted<RenderContainer>, _>(&find::root(), |line| {
            let decoration = line.configuration().decoration().expect("a decorated line");
            (
                decoration.border.and_then(|border| border.bottom),
                decoration.color,
            )
        })
        .expect("Divider must compose one decorated line");
    // It has no margin above or below, so its box is as high as the area it decorates.
    let line = t
        .frame()
        .geometry::<Mounted<RenderContainer>>(&find::root())
        .expect("one line");
    let height = line.size.expect("laid out").height;
    let side = side.expect("the line is a bottom border side");
    assert!(
        (side.width - 2.0).abs() < f64::EPSILON && (height - 2.0).abs() < f64::EPSILON,
        "a side {} wide on a box {height} high",
        side.width
    );
    assert_eq!(fill, None, "the box is not filled");
    t.finish();
}

/// `indent` is the space before the line's leading edge and `end_indent` the space after its
/// trailing one, so under RTL they stand on the right and on the left.
#[test]
fn the_indents_follow_the_reading_direction() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::Directionality;

    for (direction, left, right) in [
        (TextDirection::Ltr, 72.0, 8.0),
        (TextDirection::Rtl, 8.0, 72.0),
    ] {
        let mut t = Tester::mount_in(
            Directionality::new(
                direction,
                Constrain::loose(Size::new(400.0, 400.0)).child(Theme::new(
                    ThemeData::light(),
                    Divider::new().indent(72.0).end_indent(8.0),
                )),
            ),
            TestWindow::new(WindowSpec::new(400, 400)),
        );
        let margin = t
            .frame()
            .read::<Mounted<RenderContainer>, _>(&find::root(), |line| {
                line.configuration().margin()
            })
            .expect("Divider must compose one decorated line");
        assert_eq!((margin.left, margin.right), (left, right), "{direction:?}");
        t.finish();
    }
}
