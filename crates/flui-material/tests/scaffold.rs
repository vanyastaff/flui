//! `Scaffold` mounted in a window, proving the inset contract the `Scaffold` docs state: the
//! app bar's measured height (not a re-added `padding.top`) sets `content_top`, and the
//! floating action button is placed from `content_bottom` (which already accounts for the
//! keyboard), never from the scaffold's raw height.
//!
//! A slot's box is read through a label laid out to fill it: a `Text` under a `SizedBox` is
//! given the box's tight constraints, so the text's node has the slot's rectangle.

use flui_material::{AppBar, Card, ListTile, MaterialApp, Scaffold, TextButton, Theme, ThemeData};
use flui_objects::{RenderCustomMultiChildLayoutBox, RenderPhysicalModel};
use flui_painting::DrawOp;
use flui_painting::glyphs::FontRegistry;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalRect;
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::geometry::Size;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{Column, SizedBox, Text};
use flui_testing::frame::DrawList;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The 400 by 800 window every scaffold here fills.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 800))
}

/// A `width` by `height` box labelled `label`, its label laid out to fill it.
fn labelled_box(label: &str, width: f64, height: f64) -> SizedBox {
    SizedBox::new(width, height).child(Text::new(label))
}

#[test]
fn body_is_positioned_below_the_app_bar_with_no_padding() {
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Scaffold::new()
                .app_bar(AppBar::new().title(Text::new("Title")))
                .body(labelled_box("Body", 10.0, 10.0)),
        ),
        window(),
    );

    // The scaffold's own surface fills the window; the app bar's is the other `Material`.
    let surfaces: Vec<Option<Size>> = t
        .frame()
        .render_all::<Mounted<RenderPhysicalModel>>()
        .iter()
        .map(|surface| surface.size)
        .collect();
    assert_eq!(
        surfaces,
        vec![Some(Size::new(400.0, 800.0)), Some(Size::new(400.0, 56.0))],
        "with no safe area, the app bar's measured height is exactly toolbar_height",
    );
    assert_eq!(
        t.rect(&find::text("Body")),
        LogicalRect::new(0.0, 56.0, 10.0, 10.0),
        "the body must start exactly at the app bar's measured height, with no extra padding",
    );
    t.expect_finding(
        AuditRule::ContentOverflow,
        "the body is a 10 px box with a word in it",
    );
    t.finish();
}

/// The button stands above the keyboard: from the bottom of what the keyboard leaves
/// (800 - 300 = 500), its height and the margin up, never from the bottom of the window.
#[test]
fn floating_action_button_floats_above_the_keyboard() {
    use flui_platform::{KeyboardPlacement, SoftKeyboard};

    let keyboard = SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
        inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
    })
    .expect("a docked keyboard");
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Scaffold::new()
                .body(SizedBox::new(10.0, 10.0))
                .floating_action_button(labelled_box("Add", 56.0, 56.0)),
        ),
        window().keyboard(keyboard),
    );
    assert_eq!(
        t.rect(&find::text("Add")),
        LogicalRect::new(328.0, 428.0, 56.0, 56.0)
    );
    t.finish();
}

/// The colour and glyph size `text`'s paragraph was painted with.
fn painted_text_style(painted: &DrawList, text: &str) -> (Color, f32) {
    let mut registry = FontRegistry::new();
    for command in painted {
        let DrawOp::Paragraph {
            paragraph, fill, ..
        } = &command.op
        else {
            continue;
        };
        if paragraph.text() != text {
            continue;
        }
        let run = paragraph.runs().next().expect("painted run");
        let key = registry.prepare_run(&run).expect("painted face");
        let glyph = run
            .placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0)
            .next()
            .expect("painted glyph");
        let fill = run.fill().unwrap_or(fill);
        let color = fill.color().expect("one colour");
        return (color, glyph.key.size());
    }
    panic!("`{text}` was never painted");
}

/// A `Scaffold` body's plain `Text` paints in the theme's body style instead
/// of `MaterialApp`'s loud fallback, a nested `Material` (a `Card`) gives its
/// text the same style, and a component that styles its own text (a
/// `ListTile` title) still wins over the surface's style.
#[test]
fn plain_body_text_takes_the_theme_body_style_and_components_keep_theirs() {
    let body_color = Color::rgb(12, 34, 56);
    let mut theme = ThemeData::light();
    let roles = &mut theme.text_theme;
    roles.body_medium = roles
        .body_medium
        .clone()
        .map(|style| style.with_color(body_color).with_font_size(17.0));
    roles.body_large = roles
        .body_large
        .clone()
        .map(|style| style.with_font_size(23.0));
    let on_surface = theme.color_scheme.on_surface;

    let mut t = Tester::mount_in(
        MaterialApp::new(Scaffold::new().body(Column::new(vec![
            Text::new("plain body").boxed(),
            Card::new().child(Text::new("card body")).boxed(),
            ListTile::new().title(Text::new("tile title")).boxed(),
        ])))
        .theme(theme),
        window(),
    );

    let painted = t.frame().draw_list();
    for text in ["plain body", "card body"] {
        assert_eq!(
            painted_text_style(&painted, text),
            (body_color, 17.0),
            "`{text}` must paint in the theme's body_medium, not the app's fallback style"
        );
    }
    assert_eq!(
        painted_text_style(&painted, "tile title"),
        (on_surface, 23.0),
        "a ListTile title keeps its own body_large/on_surface style inside a Material"
    );
    t.finish();
}

/// The floating action button sits at the reading end, clear of that side's
/// safe-area inset: the right side left-to-right, the left side right-to-left.
/// A direction change on the mounted scaffold moves it there without a remount.
#[test]
fn the_floating_action_button_sits_at_the_reading_end_clear_of_that_sides_inset() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::Directionality;

    // The subtree below the `Directionality` is preserved across replacements, so a flip
    // reaches the scaffold only through its dependency.
    let scaffold = |direction: TextDirection| {
        Directionality::new(
            direction,
            crate::rebuild_exactness::StaticChild {
                inner: Theme::new(
                    ThemeData::light(),
                    Scaffold::new()
                        .body(SizedBox::new(10.0, 10.0))
                        .floating_action_button(labelled_box("Add", 56.0, 56.0)),
                )
                .boxed(),
            },
        )
    };
    // Left inset 24, right inset 40.
    let window = || {
        TestWindow::new(WindowSpec::new(400, 800).safe_area(EdgeInsets::new(0.0, 40.0, 0.0, 24.0)))
    };
    // Left-to-right: 400 - margin 16 - right inset 40 - 56. Right-to-left:
    // margin 16 + left inset 24. y = 800 - 56 - 16 either way.
    let ltr = LogicalRect::new(288.0, 728.0, 56.0, 56.0);
    let rtl = LogicalRect::new(40.0, 728.0, 56.0, 56.0);

    for (direction, expected) in [(TextDirection::Ltr, ltr), (TextDirection::Rtl, rtl)] {
        let mut t = Tester::mount_in(scaffold(direction), window());
        assert_eq!(t.rect(&find::text("Add")), expected, "{direction:?}");
        t.finish();
    }

    let mut t = Tester::mount_in(scaffold(TextDirection::Ltr), window());
    let layout_root = |t: &mut Tester| {
        t.frame()
            .only::<RenderCustomMultiChildLayoutBox>()
            .expect("Scaffold must mount exactly one CustomMultiChildLayout")
            .render
    };
    let layout = layout_root(&mut t);
    for (direction, expected) in [(TextDirection::Rtl, rtl), (TextDirection::Ltr, ltr)] {
        t.replace_root(scaffold(direction));
        assert_eq!(layout_root(&mut t), layout, "the scaffold is not remounted");
        assert_eq!(
            t.rect(&find::text("Add")),
            expected,
            "a flip to {direction:?} relays the button out at the new end"
        );
    }
    t.finish();
}

/// The body is declared before the app bar, which is drawn over it. The bar is read and tabbed
/// first, and the bar of a scaffold in the body does not pass the bar of the page.
#[test]
fn a_page_s_bar_comes_before_its_body_in_a_nested_scaffold_too() {
    let button = |name: &'static str| TextButton::new(Text::new(name)).on_pressed(|_ctx| {});
    let page = |bar: &'static str, body: BoxedView| {
        Scaffold::new()
            .app_bar(AppBar::new().title(button(bar)))
            .body(body)
    };
    let inner = page("inner bar", button("inner body").boxed());
    let mut t = Tester::mount_in(
        Theme::new(ThemeData::light(), page("outer bar", inner.boxed())),
        window(),
    );
    let order = ["outer bar", "inner bar", "inner body"];
    let tree = t.snapshot();
    let read: Vec<_> = nodes_below_window(&tree)
        .into_iter()
        .filter_map(|node| node.name.as_deref())
        .filter(|name| order.contains(name))
        .collect();
    assert_eq!(read, order, "as it is read");
    for name in order {
        t.press_keys(&["Tab"]);
        let tree = t.snapshot();
        let focused = nodes_below_window(&tree)
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.name.as_deref());
        assert_eq!(focused, Some(name));
    }
    t.finish();
}
