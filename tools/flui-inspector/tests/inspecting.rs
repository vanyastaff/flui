//! A person looks into an app: finds a node in the tree or on the picture, reads what it says
//! about itself, and follows it into the other trees and through the app's changes.

use std::time::Duration;

use flui::geometry::Rect;
use flui::painting::DrawOp;
use flui::testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui::testing::scenario::matcher::{exists, gone};
use flui::testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui::testing::{LogicalPoint, Role};
use flui::view::CloseReason;
use flui_inspector::Inspector;
use flui_runtime::snapshot::WindowSnapshotRefusal;

use crate::app::LookedInto;
use crate::window::{eventually, filled, line, tap_and_press};

/// The app, and the inspector's window once it has read it.
fn inspecting() -> (LookedInto, Tester) {
    looking_with(LookedInto::inspected())
}

fn looking_with((app, inspector): (LookedInto, Inspector)) -> (LookedInto, Tester) {
    let mut t = Tester::mount_in(inspector, TestWindow::new(WindowSpec::new(1200, 700)));
    t.settle();
    (app, t)
}

/// The row of the tree that says `name`.
fn row(name: &str) -> Find {
    find::role(Role::TreeItem).has(find::button(name))
}

/// Clicks the picture where the app's window has `x`, `y`.
fn click_picture(t: &mut Tester, x: f64, y: f64) {
    let picture = t.rect(&find::id("picture"));
    let scale = picture.width / 800.0;
    let at = LogicalPoint::new(picture.x + x * scale, picture.y + y * scale);
    t.perform(&tap_at(at));
    t.settle();
}

/// Clicks the marker that opens and closes the row that says `name`.
fn click_marker(t: &mut Tester, name: &str) {
    let row = t.rect(&row(name));
    t.perform(&tap_at(LogicalPoint::new(row.x + 9.0, row.y + 12.0)));
    t.settle();
}

/// Lets what the app told by now come, where a test expects that nothing comes of it.
fn let_come(t: &mut Tester) {
    for _ in 0..10 {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: nothing is to come, and nothing tells that nothing will"
        )]
        std::thread::sleep(Duration::from_millis(10));
        t.settle();
    }
}

/// The heading of the selected node's counterpart in `tree` that says `name`.
fn heading(tree: &str, name: &str) -> Find {
    find::id(format!("facts-{tree}")).has(find::text_containing(name))
}

#[test]
fn a_selected_widget_says_where_it_was_made_and_what_draws_it() {
    let (_app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    t.settle();
    let made_at = find::text_containing("created_at: \"tools/flui-inspector/tests/app.rs:");
    t.expect(&made_at, exists());

    // Its render object is a click away, in its own tree.
    t.tap(&find::id("facts-Render"));
    t.settle();
    t.expect(&row("RenderParagraph  \"Count 0\""), exists());
    t.expect(&row("Tally"), gone());
    t.finish();
}

/// The row of the chosen node is announced as the selected tree item, and by its node's name,
/// which its button keeps for itself: the colour alone says nothing to a screen reader.
#[test]
fn the_chosen_row_is_announced_as_selected() {
    let (_app, mut t) = inspecting();
    let chosen = row("Text  \"Count 0\"");
    assert_eq!(
        t.read(&chosen).selected,
        Some(false),
        "nothing is chosen yet"
    );
    t.tap(&find::button("Text  \"Count 0\""));
    t.settle();
    let item = t.read(&chosen);
    assert_eq!(item.selected, Some(true), "the chosen row");
    assert_eq!(item.name.as_deref(), Some("Text \"Count 0\""));
    assert_eq!(t.read(&row("Column")).selected, Some(false), "another row");
    t.finish();
}

#[test]
fn a_click_on_the_picture_selects_the_widget_shown_there_and_again_the_one_behind_it() {
    let (_app, mut t) = inspecting();
    let heading = |name: &str| heading("Widgets", name);
    // The square, over the text's first letters.
    click_picture(&mut t, 12.0, 28.0);
    t.expect(&heading("SizedBox"), exists());
    click_picture(&mut t, 13.0, 28.0);
    t.expect(&heading("Text"), exists());
    // Elsewhere a click means the front again.
    click_picture(&mut t, 4.0, 34.0);
    t.expect(&heading("SizedBox"), exists());
    t.finish();
}

#[test]
fn a_node_picked_on_the_picture_is_opened_and_scrolled_to_in_the_tree() {
    let (_app, mut t) = inspecting();
    let text = row("Text  \"Count 0\"");
    click_marker(&mut t, "Column");
    t.expect(&text, gone());
    click_picture(&mut t, 12.0, 10.0);
    t.expect(&text, exists());

    // With the library's widgets it is some hundred rows down.
    t.tap(&find::id("library-widgets"));
    t.settle();
    let shown = t.rect(&text);
    assert!(
        shown.y > 0.0 && shown.y + shown.height <= 700.0,
        "the row is in view: {shown:?}"
    );
    t.finish();
}

#[test]
fn the_panes_follow_the_app_until_told_not_to() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    t.settle();

    app.count_to(3);
    eventually(&mut t, &row("Text  \"Count 3\""), exists);
    t.expect(&row("Caption"), exists());
    t.expect(&find::text_containing("No picture"), gone());
    t.expect(&find::text("text: \"Count 3\""), exists());

    t.tap(&find::id("live"));
    app.count_to(4);
    let_come(&mut t);
    t.expect(&row("Text  \"Count 3\""), exists());

    t.tap(&find::id("live"));
    eventually(&mut t, &row("Text  \"Count 4\""), exists);
    t.finish();
}

/// The picture of a window that a plugin draws is nobody's to give, whatever it shows next: it is
/// asked for again once, and what a person holds then stays.
#[test]
fn a_window_that_has_no_picture_is_held_as_well() {
    let (mut app, mut t) = looking_with(LookedInto::pictured(WindowSnapshotRefusal::NoImage));
    t.expect(&find::text_containing("No picture: "), exists());
    t.tap(&find::id("live"));
    app.count_to(1);
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    app.count_to(2);
    let_come(&mut t);
    t.expect(&row("Text  \"Count 1\""), exists());
    t.finish();
}

/// What a person listed and selected is the same thing in each of the trees, whichever they go
/// through.
#[test]
fn a_node_is_followed_through_every_tree_and_back() {
    let (_app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    for tree in ["Render", "Layers", "Semantics", "Layers", "Widgets"] {
        t.tap(&find::id(format!("tree-{tree}")));
        let there = find::id(format!("facts-{tree}"));
        eventually(&mut t, &there, exists);
        // From here on it is this tree's node that is selected.
        t.scroll_into_view(&there);
        t.tap(&there);
        t.settle();
        t.expect(&find::text("text: \"Count 0\""), exists());
    }
    t.expect(&heading("Widgets", "Text"), exists());
    t.expect(&row("Text  \"Count 0\""), exists());
    t.finish();
}

/// A reading of the layers has the app show a frame, which is no news of the app's.
#[test]
fn an_app_that_changes_nothing_is_not_read_again() {
    let (app, mut t) = inspecting();
    t.tap(&find::id("tree-Layers"));
    let layer = row("Offset").all().first();
    eventually(&mut t, &layer, exists);
    t.tap(&layer);
    let_come(&mut t);
    let heard = app.heard();
    let_come(&mut t);
    assert_eq!(app.heard(), heard, "nothing was asked of an idle app");
    t.finish();
}

/// What a person asked for and the app could not give is theirs once it can, though they do not
/// follow the app and click nothing.
#[test]
fn a_covered_window_is_read_without_its_layers_until_it_is_in_view() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::id("live"));
    app.with_host(|host, _| host.set_window_occluded(host.primary_window(), true));
    t.tap(&find::id("tree-Layers"));
    let refused = find::text_containing("inspect.layer_tree");
    eventually(&mut t, &refused, exists);
    t.tap(&find::id("tree-Render"));
    t.expect(&row("RenderParagraph  \"Count 0\""), exists());
    t.tap(&find::id("tree-Layers"));
    eventually(&mut t, &refused, exists);
    let heard = app.heard();
    let_come(&mut t);
    assert_eq!(
        app.heard(),
        heard,
        "nothing was asked of a window that shows no frame"
    );

    app.with_host(|host, _| host.set_window_occluded(host.primary_window(), false));
    eventually(&mut t, &row("Offset").all().first(), exists);
    t.expect(&refused, gone());
    t.finish();
}

/// The frame that had the window read again is not the one its layers wait for.
#[test]
fn a_window_that_was_covered_as_it_was_followed_is_read_once_it_is_in_view() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::id("tree-Layers"));
    let layer = row("Offset").all().first();
    eventually(&mut t, &layer, exists);
    let_come(&mut t);
    app.count_to(1);
    app.with_host(|host, _| host.set_window_occluded(host.primary_window(), true));
    let refused = find::text_containing("inspect.layer_tree");
    eventually(&mut t, &refused, exists);
    t.tap(&find::id("live"));

    app.with_host(|host, _| host.set_window_occluded(host.primary_window(), false));
    eventually(&mut t, &layer, exists);
    t.finish();
}

#[test]
fn what_only_a_screen_reader_is_told_is_followed_too() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::id("tree-Semantics"));
    let spoken = find::role(Role::TreeItem).has(find::text_containing("Saved"));
    eventually(&mut t, &row("Offset").all().first(), gone);
    t.expect(&spoken, gone());
    app.say("Saved");
    eventually(&mut t, &spoken, exists);
    t.finish();
}

#[test]
fn a_node_selected_in_one_window_is_none_of_another() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    t.settle();
    // A window is offered by its name, where there are two.
    let first = find::text_containing("Window w").all().nth(0);
    t.expect(&first, gone());

    let aside = app.open_aside();
    app.count_to(1);
    eventually(&mut t, &first, exists);
    t.tap(&find::text_containing("Window w").all().nth(1));
    eventually(&mut t, &row("Text  \"Aside\""), exists);
    t.expect(&find::id("facts-Widgets"), gone());
    t.tap(&row("Text  \"Aside\""));
    t.settle();

    // The window that is looked into closes: the app has the other one still.
    let has_closed = app.with_host(move |host, _| host.request_close(aside, CloseReason::User));
    assert!(has_closed, "nothing keeps it open");
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    t.expect(&find::id("facts-Widgets"), gone());
    t.expect(&first, gone());
    t.finish();
}

#[test]
fn an_app_that_went_away_stays_on_the_desk_until_it_is_started_again() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    t.tap(&find::id("live"));
    click_marker(&mut t, "Column");
    t.expect(&find::id("facts-Widgets"), exists());

    app.quit();
    // It is asked for again by itself, and refused.
    let refused = find::text("nobody is there");
    eventually(&mut t, &refused, exists);
    t.expect(&row("Column"), exists());
    t.expect(&row("Text  \"Count 0\""), gone());
    assert_eq!(app.connections(), 1);

    // Another run is another app: it is read at once, and its nodes are chosen and closed anew.
    app.start();
    eventually(&mut t, &refused, gone);
    assert_eq!(app.connections(), 2);
    eventually(&mut t, &find::id("facts-Widgets"), gone);
    t.expect(&row("Text  \"Count 0\""), exists());
    app.count_to(1);
    t.tap(&find::id("live"));
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    t.finish();
}

/// A person who does not follow the app asked for this reading, so it is owed to them until the app
/// can give it.
#[test]
fn a_reading_that_failed_is_made_once_the_app_can_be_read() {
    let (mut app, mut t) = inspecting();
    t.tap(&find::id("live"));
    let aside = app.open_aside_unserved();
    let has_closed =
        app.with_host(|host, _| host.request_close(host.primary_window(), CloseReason::User));
    assert!(has_closed, "nothing keeps it open");
    let no_window = find::text("the app shows no window");
    let_come(&mut t);
    t.expect(&no_window, gone());

    // The app is asked again, and has no window to answer of yet.
    t.tap(&find::id("tree-Semantics"));
    eventually(&mut t, &no_window, exists);
    app.with_host(move |host, agent| host.serve_window(aside, agent));
    eventually(&mut t, &no_window, gone);
    eventually(
        &mut t,
        &find::role(Role::TreeItem).has(find::text_containing("Aside")),
        exists,
    );
    t.finish();
}

/// What a person closed and where they scrolled to is theirs, also while a tree that is read as it
/// is looked at has no rows yet.
#[test]
fn a_tree_that_is_looked_at_again_is_as_it_was_left() {
    let (_app, mut t) = inspecting();
    let text = row("Text  \"Count 0\"");
    click_marker(&mut t, "Column");
    t.expect(&text, gone());
    for other in ["Semantics", "Render", "Layers"] {
        t.tap(&find::id(format!("tree-{other}")));
        eventually(&mut t, &row("Column"), gone);
        t.tap(&find::id("tree-Widgets"));
        eventually(&mut t, &row("Column"), exists);
        t.expect(&text, gone());
    }

    // With the library's widgets there is far to scroll.
    t.tap(&find::id("library-widgets"));
    let scrolled = find::role(Role::Slider).within(find::role(Role::Pane).all());
    t.set_value(&scrolled, "40");
    t.settle();
    let was = t.read(&scrolled).value;
    assert_ne!(was.as_deref(), Some("0"), "the rows were scrolled");
    t.tap(&find::id("tree-Semantics"));
    eventually(&mut t, &find::text("Reading the tree…"), gone);
    t.settle();
    assert_eq!(
        t.read(&scrolled).value.as_deref(),
        Some("0"),
        "another tree"
    );
    t.tap(&find::id("tree-Widgets"));
    t.settle();
    assert_eq!(t.read(&scrolled).value, was);
    t.finish();
}

#[test]
fn a_node_pointed_at_in_the_tree_or_on_the_picture_is_tinted_in_both() {
    let (_app, mut t) = inspecting();
    let picture = t.rect(&find::id("picture"));
    let caption = t.rect(&row("Text  \"Count 0\""));
    assert_eq!(filled(&mut t, picture), [], "nothing is marked at first");
    assert_eq!(filled(&mut t, caption), []);

    // The row, and then the text itself, which is at the top left of the app's window.
    for (x, y) in [
        (caption.x + 60.0, caption.y + 12.0),
        (picture.x + 6.0, picture.y + 6.0),
    ] {
        let mouse = Pointer::mouse(LogicalPoint::new(x, y));
        t.perform(&Gesture::new().pointer(mouse).build());
        t.settle();
        let marked = filled(&mut t, picture);
        let [tint, name] = marked[..] else {
            panic!("a tint and a name under it: {marked:?}");
        };
        assert!(
            (tint.left() - picture.x).abs() < 0.5 && (tint.top() - picture.y).abs() < 0.5,
            "{tint:?} is at the corner of {picture:?}"
        );
        assert!(tint.width() < picture.width / 4.0, "{tint:?} is the text's");
        assert!(name.top() >= tint.bottom(), "{name:?} is under {tint:?}");
        let marked = filled(&mut t, caption);
        assert_eq!(marked.len(), 1, "the row is tinted, and no other");
    }

    let away = Pointer::mouse(LogicalPoint::new(1100.0, 600.0));
    t.perform(&Gesture::new().pointer(away).build());
    t.settle();
    assert_eq!(filled(&mut t, picture), [], "the pointer left the picture");
    assert_eq!(filled(&mut t, caption), []);
    t.finish();
}

#[test]
fn a_property_that_has_its_default_is_listed_when_asked_for() {
    let (_app, mut t) = inspecting();
    t.tap(&find::button("Text  \"Count 0\""));
    t.settle();
    let protocol = find::text_containing("protocol: ");
    t.expect(&protocol, gone());
    t.tap(&find::id("defaults"));
    t.settle();
    t.expect(&protocol, exists());
    t.finish();
}

#[test]
fn a_chain_of_only_children_is_joined_and_siblings_are_not() {
    let (_app, mut t) = inspecting();
    let lines: Vec<Rect> = t
        .frame()
        .draw_list()
        .into_iter()
        .filter_map(|command| match command.op {
            DrawOp::Line { p1, p2, .. } => {
                Some(command.transform.transform_rect(&Rect::from_points(p1, p2)))
            }
            _ => None,
        })
        .collect();
    let mut is_joined_to_the_row_above = |name: &str| {
        let row = t.rect(&row(name));
        let ends_at = |at: f64| (at - row.y).abs() < 0.5;
        let above = lines.iter().any(|line| ends_at(line.bottom()));
        let here = lines.iter().any(|line| ends_at(line.top()));
        assert_eq!(above, here, "the line at {name} has both its halves");
        above
    };
    // The page is all that the app holds, and holds the column alone.
    assert!(is_joined_to_the_row_above("Tally"));
    assert!(is_joined_to_the_row_above("Column"));
    // The text and the square's stack stand side by side in it.
    assert!(!is_joined_to_the_row_above("Text  \"Count 0\""));
    assert!(!is_joined_to_the_row_above("Stack"));
    t.finish();
}

/// The app's last frames, under the panes: what a reader of the screen is told of the one that is
/// chosen, or of the last one.
fn frames() -> Find {
    find::id("frames")
}

/// Points the mouse at the last frame, and clicks there if it `clicks`.
fn point_at_the_last_frame(t: &mut Tester, clicks: bool) {
    let strip = t.rect(&frames());
    let at = LogicalPoint::new(strip.x + strip.width - 2.0, strip.y + strip.height / 2.0);
    let mouse = Pointer::mouse(at);
    let mouse = if clicks { mouse.down().up() } else { mouse };
    t.perform(&Gesture::new().pointer(mouse).build());
    t.settle();
}

fn point_away(t: &mut Tester) {
    let away = Pointer::mouse(LogicalPoint::new(600.0, 10.0));
    t.perform(&Gesture::new().pointer(away).build());
    t.settle();
}

/// What the strip says of the frame that is chosen, or of the last one.
fn told(t: &mut Tester) -> String {
    t.read(&frames()).value.expect("a strip tells of a frame")
}

#[test]
fn a_frame_tells_the_click_the_gesture_and_the_code_that_led_to_it() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Caption"), exists);
    app.click_caption();
    eventually(&mut t, &row("Text  \"Count 2\""), exists);
    let_come(&mut t);
    point_at_the_last_frame(&mut t, true);
    let_come(&mut t);
    for said in [
        "pointer_down: mouse at 100, 180",
        "pointer_up: mouse at 100, 180",
        "Tap: won the pointer",
        "Drag: gave the pointer up",
        "handler: Caption::build, tools/flui-inspector/tests/app.rs:",
        "write: tools/flui-inspector/tests/app.rs:",
        "build: Counter",
    ] {
        t.expect(&line(said), exists());
    }

    // The frame before it came of no input: the app counted by itself.
    t.press_keys(&["ArrowLeft"]);
    let_come(&mut t);
    t.expect(&line("build: Counter"), exists());
    t.expect(&line("pointer_down"), gone());
    t.expect(&line("handler: Caption"), gone());
    // And a node that is chosen then is told in its place.
    t.tap(&row("Caption"));
    t.settle();
    t.expect(&heading("Widgets", "Caption"), exists());
    t.finish();
}

/// A key that comes before the click is shown goes on from the frame that was clicked.
#[test]
fn a_key_goes_on_from_the_frame_of_the_click_before_it() {
    let (mut app, mut t) = inspecting();
    for count in 1..=3 {
        app.count_to(count);
    }
    eventually(&mut t, &row("Text  \"Count 3\""), exists);
    let_come(&mut t);
    let strip = t.rect(&frames());
    let last = LogicalPoint::new(strip.x + strip.width - 2.0, strip.y + strip.height / 2.0);
    t.perform(&tap_at(last));
    t.press_keys(&["ArrowLeft"]);
    t.settle();
    let before_the_last = told(&mut t);
    t.press_keys(&["Home"]);
    t.settle();
    assert_ne!(told(&mut t), before_the_last);
    t.perform(&tap_and_press(last, "ArrowLeft"));
    t.settle();
    assert_eq!(told(&mut t), before_the_last);
    t.finish();
}

#[test]
fn a_frame_that_took_too_long_is_marked_and_gone_to() {
    let (mut app, mut t) = inspecting();
    app.put_on_display(Duration::from_millis(10));
    app.toil_to(1, Duration::from_millis(25));
    app.count_to(2);
    app.toil_to(3, Duration::from_millis(12));
    app.count_to(4);
    eventually(&mut t, &row("Text  \"Count 4\""), exists);
    let_come(&mut t);
    assert!(
        told(&mut t).ends_with(": 0.0 ms"),
        "the last one is in time"
    );
    t.expect(&line("2 of "), exists());
    t.tap(&find::id("Previous late"));
    let_come(&mut t);
    assert!(told(&mut t).ends_with(": 12.0 ms, 2.0 ms late"));
    t.expect(&line("12.0 ms, 2.0 ms late"), exists());
    t.tap(&find::id("Previous late"));
    let_come(&mut t);
    t.expect(&line("25.0 ms, 15.0 ms late"), exists());
    t.expect(&line("build: 25.0 ms"), exists());
    t.tap(&find::id("Next late"));
    let_come(&mut t);
    t.expect(&line("12.0 ms, 2.0 ms late"), exists());
    t.finish();
}

#[test]
fn the_frames_stand_still_under_the_pointer_and_while_the_app_is_not_followed() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    let_come(&mut t);

    let was = told(&mut t);
    point_at_the_last_frame(&mut t, false);
    app.count_to(2);
    eventually(&mut t, &row("Text  \"Count 2\""), exists);
    let_come(&mut t);
    assert_eq!(told(&mut t), was, "the pointer holds the strip");
    point_away(&mut t);
    let_come(&mut t);
    let moved = told(&mut t);
    assert_ne!(moved, was, "the strip moves on");

    t.tap(&find::id("live"));
    app.count_to(3);
    let_come(&mut t);
    assert_eq!(told(&mut t), moved, "nothing is followed");
    t.tap(&find::id("live"));
    let_come(&mut t);
    assert_ne!(told(&mut t), moved);
    t.finish();
}

#[test]
fn a_frame_of_one_window_is_none_of_another() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    let_come(&mut t);
    point_at_the_last_frame(&mut t, true);
    let_come(&mut t);
    t.expect(&line("build: Counter"), exists());
    point_away(&mut t);

    let aside = app.open_aside();
    app.count_to(2);
    eventually(
        &mut t,
        &find::text_containing("Window w").all().nth(1),
        exists,
    );
    t.tap(&find::text_containing("Window w").all().nth(1));
    eventually(&mut t, &row("Text  \"Aside\""), exists);
    t.expect(&line("build: Counter"), gone());
    app.count_to(3);
    let_come(&mut t);
    t.expect(&frames(), gone());

    // The rows of its gestures name it by a number that is not the first window's, which goes on
    // beside it.
    app.click_caption();
    app.click(aside);
    eventually(&mut t, &row("Text  \"Clicked\""), exists);
    let_come(&mut t);
    point_at_the_last_frame(&mut t, true);
    let_come(&mut t);
    for said in ["pointer_down: mouse at 100, 180", "Tap: won the pointer"] {
        t.expect(&line(said), exists());
    }
    t.expect(&line("handler: AsideState::build"), exists());
    t.expect(&line("handler: Caption"), gone());
    t.expect(&line("Drag"), gone());
    t.finish();
}

/// The app tells what came of a long press after the frame that shows it: the press comes true as
/// that frame begins.
#[test]
fn a_long_press_is_told_with_the_frame_it_led_to() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Caption"), exists);
    app.press_caption_long();
    eventually(&mut t, &row("Text  \"Count 101\""), exists);
    let_come(&mut t);
    point_at_the_last_frame(&mut t, true);
    let_come(&mut t);
    t.expect(&line("LongPress: had waited long enough"), exists());
    t.expect(&line("build: Counter"), exists());
    t.finish();
}

/// While nothing is followed, or under the pointer, the strip of another window has its first
/// frame still.
#[test]
fn the_frames_of_another_window_are_shown_while_the_app_is_not_followed() {
    let (mut app, mut t) = inspecting();
    let aside = app.open_aside();
    app.count_to(1);
    eventually(
        &mut t,
        &find::text_containing("Window w").all().nth(1),
        exists,
    );
    t.tap(&find::id("live"));
    t.tap(&find::text_containing("Window w").all().nth(1));
    eventually(&mut t, &row("Text  \"Aside\""), exists);
    t.expect(&frames(), gone());
    app.click(aside);
    eventually(&mut t, &frames(), exists);
    t.finish();
}

/// What led to a frame is asked of the app once; an app that was too busy to answer is asked
/// again, though it told nothing new.
#[test]
fn an_app_that_was_too_busy_to_name_the_code_is_asked_again() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    let_come(&mut t);
    app.be_busy();
    point_at_the_last_frame(&mut t, true);
    eventually(&mut t, &line("build: Counter"), exists);
    assert!(!app.is_busy(), "it refused to answer first");
    t.finish();
}

/// The app has shown so many frames since that the chosen one is out of the strip: it is told
/// still, and the keys go on to the first one that is kept.
#[test]
fn a_chosen_frame_stays_told_after_the_strip_let_it_go() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &row("Text  \"Count 1\""), exists);
    let_come(&mut t);
    point_at_the_last_frame(&mut t, true);
    let chosen = told(&mut t);
    point_away(&mut t);
    t.tap(&find::id("live"));
    for count in 2..310 {
        app.count_to(count);
    }
    t.tap(&find::id("live"));
    let_come(&mut t);
    assert_eq!(told(&mut t), chosen);
    t.press_keys(&["ArrowLeft"]);
    let_come(&mut t);
    assert_eq!(told(&mut t), chosen, "none before it is kept");
    t.press_keys(&["ArrowRight"]);
    let_come(&mut t);
    let first_kept = told(&mut t);
    t.press_keys(&["Home"]);
    let_come(&mut t);
    assert_eq!(told(&mut t), first_kept);
    assert_ne!(first_kept, chosen);
    t.finish();
}
