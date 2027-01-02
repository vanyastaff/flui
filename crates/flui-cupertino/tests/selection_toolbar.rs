//! The toolbar a `CupertinoApp` shows over a touch selection on iOS and
//! Android: a bar with corners of radius 8 and an arrow pointing at the
//! selection, `0xFFF6F6F6` with black labels and a shadow in the light,
//! `0xFF222222` with white labels and no shadow in the dark, one-pixel
//! dividers between commands, and chevrons stepping between pages.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use flui_cupertino::{CupertinoApp, CupertinoThemeData};
use flui_objects::{RenderClipRRect, RenderParagraph};
use flui_painting::paint::{Path, PathCommand, StrokeCap};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{DevicePixelRatio, Point, RRect, Rect};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{Alignment, DrawOp};
use flui_sdk::platform::{Brightness, TargetPlatform};
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{
    Actions, Align, CallbackAction, DefaultSelectionStyle, Directionality, GestureCommand, Intent,
    SelectionArea, SelectionStyle, Text,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

/// The bar's colours in the light and the dark.
const BAR_LIGHT: Color = Color::rgb(0xF6, 0xF6, 0xF6);
const BAR_DARK: Color = Color::rgb(0x22, 0x22, 0x22);
const DIVIDER_LIGHT: Color = Color::rgb(0xD6, 0xD6, 0xD6);
const DIVIDER_DARK: Color = Color::rgb(0x42, 0x42, 0x42);

/// A highlight no theme colour equals, so the selected word is the one
/// rect drawn in it.
const HIGHLIGHT: Color = Color::rgb(1, 2, 3);

/// Waits out the frames a gesture's answer takes to show.
fn settle(t: &mut Tester) {
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
}

/// Long presses the middle of the one paragraph the app shows.
fn long_press_middle(t: &mut Tester) {
    let paragraph = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the app shows one paragraph")
        .rect()
        .expect("the paragraph is laid out");
    let middle = LogicalPoint::new(paragraph.center().x, paragraph.center().y);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(middle)
                    .down()
                    .hold(Duration::from_millis(800))
                    .up(),
            )
            .build(),
    );
    settle(t);
}

/// An app on `platform` under a theme of `brightness`, read in `direction`,
/// showing `content`.
fn app(
    brightness: Brightness,
    direction: TextDirection,
    platform: TargetPlatform,
    width: u32,
    ratio: f64,
    height: u32,
    content: BoxedView,
) -> Tester {
    let mut theme = CupertinoThemeData::default();
    theme.brightness = Some(brightness);
    Tester::mount_in(
        CupertinoApp::new(Directionality::new(
            direction,
            DefaultSelectionStyle::new(SelectionStyle::new(HIGHLIGHT, HIGHLIGHT), content),
        ))
        .theme(theme),
        TestWindow::new(
            WindowSpec::new(width, height)
                .platform(platform)
                .scale(DevicePixelRatio::try_new(ratio).expect("a screen ratio")),
        ),
    )
}

/// What the toolbar drew, in the window's logical coordinates.
#[derive(Debug)]
struct ToolbarShapes {
    /// The rounded rects in the bar's colour, with their corner radius.
    bars: Vec<(Rect, f64)>,
    /// The corners of each path filled in the bar's colour.
    arrows: Vec<Vec<Point<f64>>>,
    /// The colours of the shadows.
    shadows: Vec<Color>,
    /// The colours of the labels.
    labels: Vec<Color>,
    /// The rects drawn in the divider's colour.
    dividers: Vec<Rect>,
}

fn corners(path: &Path, map: impl Fn(Point<f64>) -> Point<f64>) -> Vec<Point<f64>> {
    path.commands()
        .filter_map(|command| match command {
            PathCommand::MoveTo(point) | PathCommand::LineTo(point) => Some(map(point)),
            _ => None,
        })
        .collect()
}

fn toolbar_shapes(t: &mut Tester, bar: Color, divider: Color, ratio: f64) -> ToolbarShapes {
    let commands = t
        .frame()
        .draw_commands(&find::role(Role::Toolbar))
        .expect("a long press shows the toolbar");
    let mut toolbar_shapes = ToolbarShapes {
        bars: Vec::new(),
        arrows: Vec::new(),
        shadows: Vec::new(),
        labels: Vec::new(),
        dividers: commands
            .rects_of(divider)
            .into_iter()
            .map(|rect| logical(rect, ratio))
            .collect(),
    };
    for command in &commands {
        match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == bar => {
                let shape: &RRect = command.payload(*rrect);
                toolbar_shapes.bars.push((
                    logical(command.transform.transform_rect(&shape.rect), ratio),
                    shape.top_left.x,
                ));
            }
            DrawOp::Path { path, paint } if paint.color == bar => {
                let shape: &Path = command.payload(*path);
                toolbar_shapes.arrows.push(corners(shape, |point| {
                    let (x, y) = command.transform.transform_point(point.x, point.y);
                    Point::new(x / ratio, y / ratio)
                }));
            }
            DrawOp::BoxShadow { color, .. } => toolbar_shapes.shadows.push(*color),
            DrawOp::Paragraph { fill, .. } => toolbar_shapes.labels.extend(fill.color()),
            _ => {}
        }
    }
    toolbar_shapes
}

/// `rect`, drawn in device pixels at `ratio`, in logical pixels.
fn logical(rect: Rect, ratio: f64) -> Rect {
    Rect::from_ltrb(
        rect.left() / ratio,
        rect.top() / ratio,
        rect.right() / ratio,
        rect.bottom() / ratio,
    )
}

/// The highlight of the selected word, in logical pixels.
fn highlight(t: &mut Tester, ratio: f64) -> Rect {
    t.frame()
        .draw_commands(&find::root())
        .expect("the app paints")
        .rects_of(HIGHLIGHT)
        .into_iter()
        .reduce(|a, b| a.union(&b))
        .map(|rect| logical(rect, ratio))
        .expect("the selection is highlighted")
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

/// The bar, its arrow toward the selected word on the side the toolbar
/// stands, the shadow in the light only, the label and divider colours;
/// elsewhere than iOS, Android and Fuchsia none of it.
#[test]
fn the_toolbar_is_a_rounded_bar_whose_arrow_points_at_the_selection() {
    struct Case {
        name: &'static str,
        brightness: Brightness,
        direction: TextDirection,
        platform: TargetPlatform,
        ratio: f64,
        /// Where the paragraph stands in the window.
        at: Alignment,
        text: &'static str,
    }
    let case = |name, brightness, direction, platform, ratio, at, text| Case {
        name,
        brightness,
        direction,
        platform,
        ratio,
        at,
        text,
    };
    let (light, dark) = (Brightness::Light, Brightness::Dark);
    let (ltr, rtl) = (TextDirection::Ltr, TextDirection::Rtl);
    let words = "alpha beta gamma";
    for Case {
        name,
        brightness,
        direction,
        platform,
        ratio,
        at,
        text,
    } in [
        case(
            "light",
            light,
            ltr,
            TargetPlatform::iOS,
            1.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "right to left",
            light,
            rtl,
            TargetPlatform::iOS,
            1.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "dark",
            dark,
            ltr,
            TargetPlatform::iOS,
            1.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "android",
            light,
            ltr,
            TargetPlatform::Android,
            1.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "fuchsia",
            light,
            ltr,
            TargetPlatform::Fuchsia,
            1.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "ratio 2",
            light,
            ltr,
            TargetPlatform::iOS,
            2.0,
            Alignment::CENTER,
            words,
        ),
        case(
            "below a line at the top",
            light,
            ltr,
            TargetPlatform::iOS,
            1.0,
            Alignment::TOP_CENTER,
            words,
        ),
        // The word at the window's left edge: the toolbar is moved inward
        // and the tip stops short of the bar's corner.
        case(
            "a word at the edge",
            light,
            ltr,
            TargetPlatform::iOS,
            1.0,
            Alignment::CENTER_LEFT,
            "ab",
        ),
    ] {
        let at_top = at == Alignment::TOP_CENTER;
        let mut t = app(
            brightness,
            direction,
            platform,
            400,
            ratio,
            300,
            Align::new(at)
                .child(SelectionArea::new(Text::new(text)))
                .boxed(),
        );
        long_press_middle(&mut t);
        let (bar, divider, label) = if brightness == Brightness::Dark {
            (BAR_DARK, DIVIDER_DARK, Color::WHITE)
        } else {
            (BAR_LIGHT, DIVIDER_LIGHT, Color::BLACK)
        };
        let word = highlight(&mut t, ratio);
        let found = toolbar_shapes(&mut t, bar, divider, ratio);
        let [(body, radius)] = found.bars.as_slice() else {
            panic!("{name}: the toolbar draws one bar in {bar:?}: {found:?}");
        };
        assert_eq!(*radius, 8.0, "{name}: the bar's corners have radius 8");
        let [arrow] = found.arrows.as_slice() else {
            panic!("{name}: the toolbar draws one arrow in {bar:?}: {found:?}");
        };
        let [left, tip, right] = arrow.as_slice() else {
            panic!("{name}: the arrow is a triangle: {arrow:?}");
        };
        // Above the word the tip hangs 7 px under the bar; below it, 7 px
        // over it. The base runs a pixel into the bar.
        let (tip_y, base_y, toward) = if at_top {
            (body.top() - 7.0, body.top() + 1.0, tip.y < word.top())
        } else {
            (
                body.bottom() + 7.0,
                body.bottom() - 1.0,
                tip.y > word.bottom(),
            )
        };
        assert!(
            near(tip.y, tip_y) && near(left.y, base_y) && near(right.y, base_y) && !toward,
            "{name}: the arrow points from the bar at the word {word:?}: {arrow:?}, bar {body:?}"
        );
        // The tip stands over the word's middle, or 8 + 7 px in from the
        // bar's left end where the word lies left of that.
        let tip_x = word.center().x.max(body.left() + 15.0);
        assert!(
            near(tip.x, tip_x)
                && near(right.x - left.x, 14.0)
                && near(f64::midpoint(left.x, right.x), tip.x),
            "{name}: the arrow is 14 px wide, its tip at {tip_x}: {arrow:?}, bar {body:?}"
        );
        if at == Alignment::CENTER_LEFT {
            assert!(
                word.center().x < body.left() + 15.0,
                "{name}: the word lies left of the arrow's least x: {word:?}, bar {body:?}"
            );
        }
        let shadow = Color::BLACK.with_opacity(0.2);
        let expected_shadows = usize::from(brightness == Brightness::Light);
        assert_eq!(
            found
                .shadows
                .iter()
                .filter(|color| **color == shadow)
                .count(),
            expected_shadows,
            "{name}: the bar casts a shadow in the light only: {:?}",
            found.shadows
        );
        assert!(
            found.labels.len() >= 2 && found.labels.iter().all(|color| *color == label),
            "{name}: every label is {label:?}: {:?}",
            found.labels
        );
        assert!(
            found.dividers.len() + 1 == found.labels.len()
                && found
                    .dividers
                    .iter()
                    .all(|line| (line.width() - 1.0 / ratio).abs() < 0.01
                        && near(line.height(), body.height())),
            "{name}: a divider one device pixel wide stands between each two commands: {:?}",
            found.dividers
        );
        t.finish();
    }
    for platform in [TargetPlatform::Linux, TargetPlatform::MacOS] {
        let mut t = app(
            Brightness::Light,
            TextDirection::Ltr,
            platform,
            400,
            1.0,
            300,
            Align::new(Alignment::CENTER)
                .child(SelectionArea::new(Text::new("alpha beta gamma")))
                .boxed(),
        );
        long_press_middle(&mut t);
        let found = toolbar_shapes(&mut t, BAR_LIGHT, DIVIDER_LIGHT, 1.0);
        assert!(
            found.bars.is_empty() && found.arrows.is_empty(),
            "{platform:?}: no Cupertino bar shows: {found:?}"
        );
        t.finish();
    }
}
/// A toolbar under the line that the window's end pushes up over the room kept for
/// the handle still points its arrow at the line.
///
/// Red-check: tell the look the handle's foot in place of the line.
/// ```diff
/// /crates/flui-widgets/src/text/selection_menu/toolbar.rs
/// -            PlacementSide::Below => (ToolbarSide::Below, anchor.bottom() - HANDLE_ROOM),
/// +            PlacementSide::Below => (ToolbarSide::Below, anchor.bottom()),
/// ```
#[test]
fn a_toolbar_pushed_over_the_handle_still_points_at_the_line() {
    let shown = |height| {
        let mut t = app(
            Brightness::Light,
            TextDirection::Ltr,
            TargetPlatform::iOS,
            400,
            1.0,
            height,
            Align::new(Alignment::TOP_CENTER)
                .child(SelectionArea::new(Text::new("alpha beta gamma")))
                .boxed(),
        );
        long_press_middle(&mut t);
        let found = toolbar_shapes(&mut t, BAR_LIGHT, DIVIDER_LIGHT, 1.0);
        let word = highlight(&mut t, 1.0);
        let [(body, _)] = found.bars.as_slice() else {
            panic!("the toolbar draws one bar: {found:?}");
        };
        let body = *body;
        t.finish();
        (body, word, found.arrows)
    };
    let (free, _, _) = shown(300);
    // The window keeps 8 px under the box, which ends 7 px under the bar; fourteen
    // pixels less than that push the box up by fourteen, over the handle's room.
    let height = (free.bottom() + 7.0 + 8.0 - 14.0).ceil();
    let (body, word, arrows) = shown(height as u32);
    let pushed = free.top() - body.top();
    assert!(
        pushed > 12.0 && pushed < 18.0 && body.top() - 7.0 > word.bottom(),
        "the bar moved up by {pushed} and covers no word: {body:?}, {word:?}"
    );
    let [arrow] = arrows.as_slice() else {
        panic!("the toolbar draws one arrow: {arrows:?}");
    };
    let [_, tip, _] = arrow.as_slice() else {
        panic!("the arrow is a triangle: {arrow:?}");
    };
    assert!(
        near(tip.y, body.top() - 7.0) && near(tip.x, word.center().x),
        "the arrow points up at the word {word:?}: {arrow:?}, bar {body:?}"
    );
}

/// A window with room for the toolbar on neither side of the line, the
/// toolbar placed over it and under it: the bar covers the selection and
/// draws no arrow, which would point away from it.
#[test]
fn a_toolbar_that_covers_the_selection_draws_no_arrow() {
    for (name, height, at) in [
        ("over the line", 70, Alignment::CENTER),
        ("under a line at the top", 50, Alignment::TOP_CENTER),
    ] {
        let mut t = app(
            Brightness::Light,
            TextDirection::Ltr,
            TargetPlatform::iOS,
            400,
            1.0,
            height,
            Align::new(at)
                .child(SelectionArea::new(Text::new("alpha beta gamma")))
                .boxed(),
        );
        long_press_middle(&mut t);
        let found = toolbar_shapes(&mut t, BAR_LIGHT, DIVIDER_LIGHT, 1.0);
        let word = highlight(&mut t, 1.0);
        let [(body, _)] = found.bars.as_slice() else {
            panic!("{name}: the toolbar draws one bar: {found:?}");
        };
        assert!(
            body.top() < word.bottom() && body.bottom() > word.top() && found.arrows.is_empty(),
            "{name}: a bar over the word {word:?} draws no arrow: {found:?}"
        );
        t.finish();
    }
}

#[derive(Clone, Copy, Debug)]
struct Go;
impl Intent for Go {}

/// Whether the chevron drawn inside the button `label` points left, after
/// checking its shape: two strokes 2 px wide with round caps, from the top
/// end to the tip and from the tip to the bottom end, the ends 10 px apart
/// one above the other, the tip 5 px to one side at half height, the whole
/// centred in the button. `None` when the button draws no chevron.
fn chevron_points_left(t: &mut Tester, label: &str) -> Option<bool> {
    let button = t.rect(&find::button(label));
    let commands = t.frame().draw_commands(&find::role(Role::Toolbar)).ok()?;
    let inside = |x: f64| x >= button.x && x <= button.x + button.width;
    let lines: Vec<(Point<f64>, Point<f64>)> = commands
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Line { p1, p2, paint }
                if paint.color == Color::BLACK
                    && paint.stroke_width == 2.0
                    && paint.stroke_cap == StrokeCap::Round =>
            {
                let (x1, y1) = command.transform.transform_point(p1.x, p1.y);
                let (x2, y2) = command.transform.transform_point(p2.x, p2.y);
                Some((Point::new(x1, y1), Point::new(x2, y2)))
            }
            _ => None,
        })
        .filter(|(a, b)| inside(a.x) && inside(b.x))
        .collect();
    let [(top, tip), (tip_again, bottom)] = lines.as_slice() else {
        return None;
    };
    let centre_x = button.x + button.width / 2.0;
    let centre_y = button.y + button.height / 2.0;
    let shape = near(tip.x, tip_again.x)
        && near(tip.y, tip_again.y)
        && near(top.x, bottom.x)
        && near(bottom.y - top.y, 10.0)
        && near((tip.x - top.x).abs(), 5.0)
        && near(tip.y, f64::midpoint(top.y, bottom.y))
        && near(f64::midpoint(top.x, tip.x), centre_x)
        && near(tip.y, centre_y);
    assert!(
        shape,
        "{label}: the chevron is half a 10 px square turned 45 degrees, centred in its \
         button {button:?}: {lines:?}"
    );
    Some(tip.x < top.x)
}

fn buttons_named(t: &mut Tester, label: &str) -> usize {
    t.find_all(&find::button(label).all()).len()
}

/// A narrow toolbar shows its commands in pages: the next chevron points
/// forward, the back chevron backward, both mirrored right to left, and a
/// command of a later page runs.
#[test]
fn a_narrow_toolbar_steps_between_pages_with_its_chevrons() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let chosen = Rc::new(Cell::new(0));
        let heard = Rc::clone(&chosen);
        let mut t = app(
            Brightness::Light,
            direction,
            TargetPlatform::iOS,
            150,
            1.0,
            300,
            Actions::new(
                Align::new(Alignment::CENTER).child(
                    SelectionArea::new(Text::new("alpha beta"))
                        .menu_command(GestureCommand::new("Go", Go)),
                ),
            )
            .action(CallbackAction::new(move |_ctx, _: &Go| {
                heard.set(heard.get() + 1);
            }))
            .boxed(),
        );
        long_press_middle(&mut t);
        let rtl = direction == TextDirection::Rtl;
        assert_eq!(
            (buttons_named(&mut t, "More"), buttons_named(&mut t, "Back")),
            (1, 0),
            "{direction:?}: the first page of a narrow toolbar ends in the next button"
        );
        assert_eq!(
            chevron_points_left(&mut t, "More"),
            Some(rtl),
            "{direction:?}: the next chevron points the way the pages read"
        );
        let mut steps = 0;
        while buttons_named(&mut t, "Go") == 0 {
            assert!(steps < 4, "{direction:?}: Go shows on a later page");
            t.tap(&find::button("More"));
            settle(&mut t);
            steps += 1;
        }
        assert_eq!(
            buttons_named(&mut t, "Back"),
            1,
            "{direction:?}: a later page starts with the back button"
        );
        assert_eq!(
            chevron_points_left(&mut t, "Back"),
            Some(!rtl),
            "{direction:?}: the back chevron points against the way the pages read"
        );
        t.tap(&find::button("Go"));
        settle(&mut t);
        assert_eq!(
            chosen.get(),
            1,
            "{direction:?}: a command of a later page runs"
        );
        t.finish();
    }
}

/// A chevron turns the page over a fade of 125 ms out and 125 ms in: the page
/// that leaves shows until it is faded out.
///
/// Red-check: turn the pages at once.
/// ```diff
/// src/selection_toolbar.rs
/// -const PAGE_FADE: Duration = Duration::from_millis(125);
/// +const PAGE_FADE: Duration = Duration::from_millis(1);
/// ```
#[test]
fn a_page_fades_out_before_the_next_one_shows() {
    let mut t = app(
        Brightness::Light,
        TextDirection::Ltr,
        TargetPlatform::iOS,
        150,
        1.0,
        300,
        Align::new(Alignment::CENTER)
            .child(
                SelectionArea::new(Text::new("alpha beta"))
                    .menu_command(GestureCommand::new("Go", Go)),
            )
            .boxed(),
    );
    long_press_middle(&mut t);
    let next = t.rect(&find::button("More")).center();
    let finger = HeldPointer::touch();
    finger.press(&mut t, next);
    finger.release(&mut t);
    t.pump_for(Duration::from_millis(64));
    assert_eq!(buttons_named(&mut t, "Back"), 0, "the first page fades out");
    t.pump_for(Duration::from_millis(100));
    assert_eq!(buttons_named(&mut t, "Back"), 1, "the next page shows");
    t.pump_for(Duration::from_millis(200));
    t.finish();
}

/// A tap held on a button tints the whole of it, the page button too, and
/// a finger that moves away clears it. The bar cuts the tint to its own corners.
///
/// Red-check: tint the buttons at rest; write the press of a command nowhere; follow it with no
/// repaint; leave the corners uncut.
/// ```diff
/// src/selection_toolbar.rs
/// -        if self.states.value().contains_state(WidgetState::Pressed) {
/// +        if !self.states.value().contains_state(WidgetState::Pressed) {
/// ```
/// ```diff
/// src/selection_toolbar.rs
/// -                .states(self.states.clone()),
/// +                ,
/// ```
/// ```diff
/// src/selection_toolbar.rs
/// -        Some(Rc::new(self.states.clone()))
/// +        None
/// ```
/// ```diff
/// src/selection_toolbar.rs
/// -        .child(ClipRRect::circular(CORNER_RADIUS).child(pages));
/// +        .child(pages);
/// ```
#[test]
fn a_pressed_button_is_tinted_while_its_tap_is_held() {
    for (brightness, tint) in [
        (Brightness::Light, Color::rgba(0, 0, 0, 0x10)),
        (Brightness::Dark, Color::rgba(0xFF, 0xFF, 0xFF, 0x10)),
    ] {
        let mut t = app(
            brightness,
            TextDirection::Ltr,
            TargetPlatform::iOS,
            150,
            1.0,
            300,
            Align::new(Alignment::CENTER)
                .child(
                    SelectionArea::new(Text::new("alpha beta"))
                        .menu_command(GestureCommand::new("Go", Go)),
                )
                .boxed(),
        );
        long_press_middle(&mut t);
        let body = {
            let (bar, divider) = match brightness {
                Brightness::Dark => (BAR_DARK, DIVIDER_DARK),
                Brightness::Light => (BAR_LIGHT, DIVIDER_LIGHT),
            };
            toolbar_shapes(&mut t, bar, divider, 1.0).bars[0].0
        };
        assert!(
            clips(&mut t).iter().any(|(rect, radius)| {
                near(rect.left(), body.left())
                    && near(rect.right(), body.right())
                    && near(rect.top(), body.top())
                    && near(rect.bottom(), body.bottom())
                    && *radius == 8.0
            }),
            "{brightness:?}: the bar {body:?} cuts its buttons to its corners: {:?}",
            clips(&mut t)
        );
        let tinted = |t: &mut Tester| {
            t.frame()
                .draw_commands(&find::role(Role::Toolbar))
                .expect("the toolbar shows")
                .rects_of(tint)
        };
        assert_eq!(tinted(&mut t), [], "{brightness:?}: nothing is pressed");
        for label in ["Copy", "More"] {
            let button = t.rect(&find::button(label));
            let finger = HeldPointer::touch();
            finger.press(&mut t, button.center());
            t.pump_for(Duration::from_millis(150));
            let rects = tinted(&mut t);
            let [rect] = rects.as_slice() else {
                panic!("{brightness:?}: {label} alone is tinted: {rects:?}");
            };
            assert!(
                near(rect.left(), button.x)
                    && near(rect.top(), button.y)
                    && near(rect.width(), button.width)
                    && near(rect.height(), button.height),
                "{brightness:?}: the tint covers {label} {button:?}: {rect:?}"
            );
            let outside = LogicalPoint::new(button.center().x, button.y + 150.0);
            finger.move_to(&mut t, outside);
            assert_eq!(
                tinted(&mut t),
                [],
                "{brightness:?}: a finger that moved off {label} presses nothing"
            );
            finger.release(&mut t);
        }
        t.finish();
    }
}

/// A command wider than its page is cut with an ellipsis beside the page
/// button, not painted past the bar.
///
/// Red-check: cut no label.
/// ```diff
/// src/selection_toolbar.rs
/// -                            .overflow(TextOverflow::Ellipsis),
/// +                            ,
/// ```
#[test]
fn a_label_wider_than_its_page_ends_in_an_ellipsis() {
    let label = "Look this up in the dictionary";
    let mut t = app(
        Brightness::Light,
        TextDirection::Ltr,
        TargetPlatform::iOS,
        150,
        1.0,
        300,
        Align::new(Alignment::CENTER)
            .child(
                SelectionArea::new(Text::new("alpha beta"))
                    .menu_command(GestureCommand::new(label, Go)),
            )
            .boxed(),
    );
    long_press_middle(&mut t);
    let mut steps = 0;
    while buttons_named(&mut t, label) == 0 {
        assert!(steps < 4, "the wide command shows on a later page");
        t.tap(&find::button("More"));
        settle(&mut t);
        steps += 1;
    }
    let shown: Vec<String> = t
        .frame()
        .read_all::<RenderParagraph, _>(|paragraph| {
            let painter = paragraph.painter();
            let text = painter.text().expect("a paragraph has a text");
            let mut text = text.to_plain_text().to_string();
            let hidden: Vec<Range<usize>> = painter.hidden_text().collect();
            for range in hidden.into_iter().rev() {
                text.replace_range(range, "…");
            }
            text
        })
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert!(
        shown.iter().any(|text| {
            text.strip_suffix('…')
                .is_some_and(|start| !start.is_empty() && label.starts_with(start))
        }),
        "the label is cut with an ellipsis: {shown:?}"
    );
    t.finish();
}

/// The rounded rects the toolbar cuts its content to, with their corner radius.
fn clips(t: &mut Tester) -> Vec<(Rect, f64)> {
    t.frame()
        .read_all::<Mounted<RenderClipRRect>, _>(|clip| clip.configuration().shape().0.top_left.x)
        .into_iter()
        .map(|(geometry, radius)| {
            let rect = geometry.rect().expect("the clip is laid out");
            (rect, radius)
        })
        .collect()
}
