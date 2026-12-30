//! `flui_material::TextField` mounted in a window, driven through real taps, the window's focus
//! and real controller mutation, asserting on the composed `InputDecorator`'s and
//! `RenderEditable`'s mounted, resolved state.
//!
//! # Focus ownership
//!
//! Each test mounts its own window, whose runtime owns its focus manager. Tests pass an explicit
//! [`FocusNode`] into the field, so parallel tests share no focus state and need no
//! serialization.
//!
//! # What's proven here
//!
//! A live focus change reaches a mounted render tree on the next frame —
//! `flui-widgets/tests/text_field.rs`'s
//! `requesting_focus_via_the_controllers_published_node_reveals_the_caret_after_a_tick`
//! proves this for `EditableTextState`'s own internal listener driving
//! `RenderEditable`'s `show_caret`. This file proves the *next* layer:
//! that `TextField`'s own node listener (registered against the same explicit
//! node as `EditableTextState`)
//! reaches its composed `InputDecorator`, and that its controller listener
//! reaches the decorator's `is_empty`-driven hint visibility — neither of
//! which `EditableTextState`'s own plumbing would produce on its own, since
//! `InputDecorator`'s `focused`/`is_empty` are `TextField`-level build
//! inputs, not something `EditableText` itself exposes upward.
//!
//! Three tests stay on the widget harness, each naming the read the scenario tester lacks:
//! the build owner's pending external builds and the root focus scope a retained node is
//! attached to again, a node's placeholder, invalid and required states and live region, and
//! the text store an input method reads.

// a panic IS the failure report in test code (docs/PANIC-POLICY.md)

use crate::common;

use std::rc::Rc;

use common::{lay_out, tight};
use flui_material::{InputDecoration, TextField, Theme, ThemeData};
use flui_objects::{RenderDecoratedBox, RenderEditable, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::Rect;
use flui_sdk::interaction::FocusNode;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::ViewExt;
use flui_sdk::widgets::{SizedBox, TextEditingController};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A window `width` by `height`.
fn window(width: u32, height: u32) -> TestWindow {
    TestWindow::new(WindowSpec::new(width, height))
}

/// A tap at the centre of `at`, in window coordinates.
fn tap_at_centre(t: &mut Tester, at: Rect) {
    let centre = at.center();
    t.perform(&tap_at(LogicalPoint::new(centre.x, centre.y)));
}

/// The decoration of the field's one decorated container, as its `Debug` spells it.
fn decoration(t: &mut Tester) -> String {
    t.frame()
        .read::<Mounted<RenderDecoratedBox>, String>(&find::root(), |container| {
            format!("{:?}", container.configuration().decoration())
        })
        .expect("TextField must compose an InputDecorator's DecoratedBox")
}

/// The window rect of the one render object of type `R`.
fn rect_of<R: std::any::Any>(t: &mut Tester) -> Rect {
    t.frame()
        .only::<R>()
        .expect("one render object of the type")
        .rect()
        .expect("it is laid out")
}

// ============================================================================
// Focus round-trip — a REAL tap, not a direct `request_focus` call
// ============================================================================

/// Tapping anywhere in the decorated area focuses the field, which reaches
/// the composed `InputDecorator` (the active-indicator color/width flips to
/// the focused branch) — and unfocusing reverts it. Exercises the full
/// production path: the press's `Listener` → `FocusNode::request_focus` →
/// `MaterialTextFieldState`'s own node listener →
/// `rebuild_handle().schedule(reason)` → a headless `tick()`.
///
/// Mutation red-check: delete `MaterialTextFieldState::init_state`'s focus-listener
/// registration (or its `rebuild.schedule(reason)` call) — `tick()` then drains
/// nothing, the decorator keeps rendering its first build's `focused: false`
/// resolution, and the "after tap" assertion below fails.
pub fn tapping_the_decorated_area_focuses_the_field_and_reaches_the_decorator() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let controller = TextEditingController::new();
    let focus_node = FocusNode::with_debug_label("tap-round-trip");

    let mut t = Tester::mount_in(
        Theme::new(
            theme,
            TextField::new(controller)
                .decoration(labelled())
                .focus_node(Rc::clone(&focus_node)),
        ),
        window(300, 100),
    );

    let unfocused = decoration(&mut t);
    assert!(
        unfocused.contains(&format!("{:?}", colors.on_surface_variant)),
        "an unfocused, untapped field must render the plain M3 indicator color, got: {unfocused}"
    );

    // A real tap inside the decorated area — not a direct
    // `FocusManager::request_focus` call. The container keeps its content
    // height inside the window, so the tap aims at its own centre.
    let container = rect_of::<Mounted<RenderDecoratedBox>>(&mut t);
    tap_at_centre(&mut t, container);
    t.pump();

    let focused = decoration(&mut t);
    assert!(
        focused.contains(&format!("{:?}", colors.primary)),
        "tapping the decorated area must focus the field and reach the decorator's focused \
         indicator color, got: {focused}"
    );

    // Round trip: unfocusing must revert it, and the press's tap, which the
    // field's double-tap holds for the double-tap time, takes no focus back.
    focus_node.unfocus();
    t.pump_for(std::time::Duration::from_millis(16 * 40));
    assert!(
        !focus_node.has_focus(),
        "a focus moved on after the press stays moved"
    );

    let reverted = decoration(&mut t);
    assert!(
        reverted.contains(&format!("{:?}", colors.on_surface_variant)),
        "unfocusing must revert the decorator to the plain indicator color, got: {reverted}"
    );
    t.finish();
}

// ============================================================================
// enabled: both sinks agree
// ============================================================================

// ============================================================================
// enabled resolution chain — decoration-only value respected, override wins
// ============================================================================

// ============================================================================
// Unmount — the exact node listener must not leak
// ============================================================================

/// Stays on the widget harness: it reads the build owner's pending external builds
/// (`with_build_owner_mut(BuildOwner::pending_external_builds)`), the painted frame count
/// and attaches a retained node to the root focus scope (`focus_manager().root_scope()`),
/// none of which the scenario tester reads.
#[expect(
    deprecated,
    reason = "ADR-0400: reads pending external builds and attaches a node to the root focus scope"
)]
pub fn replacing_and_unmounting_the_field_withdraws_its_node_subscription() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let controller = TextEditingController::new();
    let previous = FocusNode::with_debug_label("previous field node");
    let replacement = FocusNode::with_debug_label("replacement field node");
    let mut laid = lay_out(
        Theme::new(
            theme.clone(),
            TextField::new(controller.clone()).focus_node(Rc::clone(&previous)),
        ),
        tight(300.0, 100.0),
    );

    laid.pump_widget(Theme::new(
        theme.clone(),
        TextField::new(controller).focus_node(Rc::clone(&replacement)),
    ));
    let _ = replacement.request_focus();
    laid.tick();
    let decorated_box = laid
        .try_find_by_render_type("RenderDecoratedBox")
        .expect("replacement field's decorated box");
    let focused = laid
        .render_debug_field(decorated_box, "decoration")
        .expect("resolved decoration");
    assert!(
        focused.contains(&format!("{:?}", colors.primary)),
        "the effective replacement node must focus the mounted decorator: {focused}"
    );

    replacement.unfocus();
    laid.tick();
    let unfocused = laid
        .render_debug_field(decorated_box, "decoration")
        .expect("resolved unfocused decoration");
    assert!(unfocused.contains(&format!("{:?}", colors.on_surface_variant)));
    // A retained external node may be reused elsewhere in the presentation.
    // Detached nodes suppress policy notifications, so reattach it before
    // checking that its former field subscription has been withdrawn.
    let reused_previous = laid
        .focus_manager()
        .root_scope()
        .attach_node(&previous)
        .expect("reuse the outgoing field node");
    assert_eq!(
        laid.with_build_owner_mut(|owner| owner.pending_external_builds()),
        0
    );
    let painted = laid.painted_frame_count();
    // This notifies the retained old node without requesting a root rebuild
    // or moving focus through another mounted widget.
    previous.set_skip_traversal(true);
    // Inspect accepted rebuild work before the frame drains it: a no-op
    // rebuild need not produce a new layer tree or change decoration.
    assert_eq!(
        laid.with_build_owner_mut(|owner| owner.pending_external_builds()),
        0,
        "the outgoing node must not enqueue work for the replacement field"
    );
    laid.tick();
    assert_eq!(
        laid.painted_frame_count(),
        painted,
        "the outgoing node must not schedule the replacement field"
    );
    assert_eq!(
        laid.render_debug_field(decorated_box, "decoration")
            .expect("decoration after old-node notification"),
        unfocused
    );

    laid.pump_widget(Theme::new(theme, SizedBox::new(300.0, 100.0)));
    assert!(laid.try_find_by_render_type("RenderEditable").is_none());
    let reused_replacement = laid
        .focus_manager()
        .root_scope()
        .attach_node(&replacement)
        .expect("reuse the unmounted field node");
    let painted = laid.painted_frame_count();
    assert_eq!(
        laid.with_build_owner_mut(|owner| owner.pending_external_builds()),
        0
    );
    previous.set_skip_traversal(false);
    replacement.set_skip_traversal(true);
    assert_eq!(
        laid.with_build_owner_mut(|owner| owner.pending_external_builds()),
        0,
        "retained nodes must not enqueue work for a disposed field"
    );
    laid.tick();
    assert_eq!(
        laid.painted_frame_count(),
        painted,
        "retained nodes must not schedule a disposed field"
    );
    assert!(laid.try_find_by_render_type("RenderEditable").is_none());
    drop(reused_replacement);
    drop(reused_previous);
}

// ============================================================================
// Disable-while-focused: focus is lost, and re-enabling does not restore it
// ============================================================================

// ============================================================================
// Whole-area tap — a point clearly outside EditableText's own rect
// ============================================================================

// ============================================================================
// Live plumbing — typing reaches the decorator's hint visibility
// ============================================================================

// ============================================================================
// on_submitted — forwarded to the composed EditableText, fires on Enter
// ============================================================================

// ============================================================================
// Caret color — error vs. primary
// ============================================================================

// ============================================================================
// Hover — delegated entirely to the decorator, not double-tracked
// ============================================================================

// ============================================================================
// Decoration passthrough
// ============================================================================

// ============================================================================
// Parity anchor — "TextField errorText trumps helperText" (`flutter/flutter@3.50.1 packages/flutter/test/material/text_field_test.dart:5510`)
// ============================================================================

// ============================================================================
// Supporting line — below the indicator, outside the container
// ============================================================================

/// The error line sits below the active indicator, outside the decorated
/// container: its top is the M3 4dp gap below the container's bottom edge
/// (where the indicator is drawn), it starts where the content starts, the
/// field's content stays above the indicator, and a tap on the error line is
/// not a tap on the field.
///
/// Fails if the error line is laid out inside the container: its top is
/// then above the indicator, and the container's tap target covers it.
pub fn error_line_sits_below_the_indicator_outside_the_tap_target() {
    let focus_node = FocusNode::with_debug_label("error-line");
    let decoration = InputDecoration {
        label_text: Some("Title".to_owned()),
        error_text: Some("Enter a title".to_owned()),
        filled: true,
        ..InputDecoration::default()
    };

    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            TextField::new(TextEditingController::new())
                .decoration(decoration)
                .focus_node(Rc::clone(&focus_node)),
        ),
        window(300, 150),
    );

    let container = rect_of::<Mounted<RenderDecoratedBox>>(&mut t);
    let indicator_bottom = container.bottom();
    let indicator_top = indicator_bottom - 1.0;

    let content = rect_of::<RenderEditable>(&mut t);
    assert!(
        content.bottom() <= indicator_top,
        "the content must stay above the indicator: content bottom {}, indicator top \
         {indicator_top}",
        content.bottom()
    );

    let error = t
        .frame()
        .geometry::<RenderParagraph>(&find::text("Enter a title"))
        .expect("the error line renders")
        .rect()
        .expect("the error line is laid out");
    assert!(
        (error.top() - (indicator_bottom + 4.0)).abs() < 1e-9,
        "the error line must start 4dp below the indicator: error top {}, indicator bottom \
         {indicator_bottom}",
        error.top()
    );
    assert!(
        (error.left() - content.left()).abs() < 1e-9,
        "the error line must start where the content starts: error left {}, content left {}",
        error.left(),
        content.left()
    );

    tap_at_centre(&mut t, error);
    t.pump();
    assert!(
        !focus_node.has_focus(),
        "a tap on the error line must not focus the field"
    );

    tap_at_centre(&mut t, container);
    t.pump();
    assert!(
        focus_node.has_focus(),
        "a tap on the container must focus the field"
    );
    t.finish();
}

/// A screen reader reaching the field hears its label as the field's name,
/// its hint as the placeholder, its error as an invalid state and that it is
/// required; the label
/// and hint are not announced a second time as loose text, and the error line
///
/// Stays on the widget harness: the scenario tester's node carries no placeholder, invalid
/// or required state and no live region.
/// is a polite live region, read when it appears.
pub fn the_field_carries_its_label_hint_and_error_for_assistive_technology() {
    use flui_testing::a11y::{Live, Role};

    let decoration = InputDecoration {
        label_text: Some("Email".to_owned()),
        hint_text: Some("name@example.com".to_owned()),
        error_text: Some("Enter an email".to_owned()),
        ..InputDecoration::default()
    };
    let mut laid = lay_out(
        Theme::new(
            ThemeData::light(),
            TextField::new(TextEditingController::new())
                .decoration(decoration)
                .required(true),
        ),
        tight(300.0, 150.0),
    );
    laid.enable_semantics();
    laid.pump();
    let tree = laid.a11y_tree().expect("semantics enabled");

    let field = tree
        .find(Role::TextInput)
        .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
    assert_eq!(field.label(), Some("Email"), "{}", tree.describe());
    assert_eq!(
        field.raw().placeholder(),
        Some("name@example.com"),
        "{}",
        tree.describe()
    );
    assert!(field.raw().invalid().is_some(), "{}", tree.describe());
    assert!(field.raw().is_required(), "{}", tree.describe());
    assert_eq!(
        field.raw().description(),
        Some("Enter an email"),
        "the error describes the field\n{}",
        tree.describe()
    );
    assert_eq!(
        tree.find_all_by_label("Email").len(),
        1,
        "the label is announced once, as the field's name\n{}",
        tree.describe()
    );
    assert!(
        tree.find_all_by_label("name@example.com").is_empty(),
        "the hint is the placeholder, not loose text\n{}",
        tree.describe()
    );
    assert!(
        tree.nodes().any(|node| node.live() == Some(Live::Polite)),
        "the error line is a polite live region\n{}",
        tree.describe()
    );
}

// ============================================================================
// Text input — the field's text store reports what it asks of the input method
// ============================================================================

/// `TextField::text_input` and `TextFormField::text_input` reach the
/// text store the input method reads, and a rebuild that changes it reaches
/// the store too.
///
/// Mutation red-check: drop `.text_input(view.text_input)` where
/// `TextField` builds its `EditableText` — the store keeps reporting free text.
///
/// Stays on the widget harness: it mounts with an input method (`mount_with_ime`) and reads the
/// active text store, which the scenario tester has no read of.
pub fn the_text_input_reaches_the_text_store() {
    use flui_material::TextFormField;
    use flui_sdk::platform::text_store::{EnterAction, TextInputOptions, TextInputPurpose};

    let controller = TextEditingController::new();
    let focus_node = FocusNode::with_debug_label("purpose");
    let mut harness = flui_testing::widgets::harness::mount_with_ime(Theme::new(
        ThemeData::light(),
        SizedBox::new(300.0, 100.0).child(
            TextField::new(controller)
                .focus_node(Rc::clone(&focus_node))
                .text_input(
                    TextInputOptions::new(TextInputPurpose::Email).enter_action(EnterAction::Next),
                ),
        ),
    ));
    let _ = focus_node.request_focus();
    harness.tick();
    let store = harness.active_text_store().expect("focused store");
    assert_eq!(
        store.status().text_input,
        TextInputOptions::new(TextInputPurpose::Email).enter_action(EnterAction::Next)
    );

    let form_controller = TextEditingController::new();
    let form_focus = FocusNode::with_debug_label("form purpose");
    let mut form = flui_testing::widgets::harness::mount_with_ime(Theme::new(
        ThemeData::light(),
        SizedBox::new(300.0, 100.0).child(
            TextFormField::new(form_controller)
                .focus_node(Rc::clone(&form_focus))
                .text_input(TextInputOptions::new(TextInputPurpose::Phone)),
        ),
    ));
    let _ = form_focus.request_focus();
    form.tick();
    let store = form.active_text_store().expect("focused form store");
    assert_eq!(
        store.status().text_input,
        TextInputOptions::new(TextInputPurpose::Phone)
    );
}

/// `autofocus(true)` on a `TextField` and on a `TextFormField` reaches the
/// field's own node: the field holds the focus once mounted, and without it
/// nothing is focused.
pub fn an_autofocus_field_takes_the_focus_on_mount() {
    type Field = fn(Rc<FocusNode>, bool) -> flui_sdk::view::BoxedView;
    let cases: [(&str, Field); 2] = [
        ("TextField", |node, autofocus| {
            TextField::new(TextEditingController::new())
                .decoration(labelled())
                .focus_node(node)
                .autofocus(autofocus)
                .boxed()
        }),
        ("TextFormField", |node, autofocus| {
            flui_material::TextFormField::new(TextEditingController::new())
                .decoration(labelled())
                .focus_node(node)
                .autofocus(autofocus)
                .boxed()
        }),
    ];
    for (name, field) in cases {
        for autofocus in [true, false] {
            let node = FocusNode::with_debug_label(name);
            let mut t = Tester::mount_in(
                Theme::new(ThemeData::light(), field(Rc::clone(&node), autofocus)),
                window(300, 100),
            );
            t.pump();
            assert_eq!(
                node.has_primary_focus(),
                autofocus,
                "{name} with autofocus({autofocus})"
            );
            t.finish();
        }
    }
}

/// A field under a `Theme` highlights its selection in the theme's colours:
/// `primary` at 40 % while focused, `on_surface` at 16 % after a blur.
///
/// Mutation red-check: drop the `DefaultSelectionStyle` that `Theme::new`
/// wraps its child in; the field falls back to `SelectionStyle::default()`'s
/// blue and both assertions fail.
///
/// The highlight is read as the selection rectangles the frame paints.
pub fn a_field_highlights_its_selection_in_the_theme_colours() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let controller = TextEditingController::with_text("hello world");
    let focus_node = FocusNode::with_debug_label("themed selection");
    let mut t = Tester::mount_in(
        Theme::new(
            theme,
            TextField::new(controller.clone())
                .decoration(labelled())
                .focus_node(Rc::clone(&focus_node)),
        ),
        window(300, 100),
    );
    let highlights = |t: &mut Tester| -> Vec<Color> {
        t.frame()
            .draw_commands(&find::role(flui_protocol::wire::Role::TextInput))
            .expect("the field paints")
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { paint, .. } | DrawOp::RRect { paint, .. } => Some(paint.color),
                _ => None,
            })
            .collect()
    };
    let _ = focus_node.request_focus();
    controller.set_selection(0, 5);
    t.pump();
    let focused = colors.primary.with_opacity(0.40);
    assert!(
        highlights(&mut t).contains(&focused),
        "a focused field highlights with the theme's primary: {:?}",
        highlights(&mut t)
    );
    focus_node.unfocus();
    t.pump();
    let blurred = colors.on_surface.with_opacity(0.16);
    assert!(
        highlights(&mut t).contains(&blurred),
        "a blurred field dims to the theme's on_surface: {:?}",
        highlights(&mut t)
    );
    t.finish();
}

/// A decoration that labels the field "Title", as an application names its field.
fn labelled() -> InputDecoration {
    InputDecoration {
        label_text: Some("Title".to_owned()),
        ..InputDecoration::default()
    }
}

/// `lines` reaches the field inside a `TextField` and a `TextFormField`: it
/// stands three lines tall under its label before a character is typed, its
/// decoration around it, grows to five and takes a break from Enter.
pub fn a_field_of_many_lines_stands_tall_and_takes_breaks() {
    use flui_material::TextFormField;
    use flui_sdk::widgets::FieldLines;

    let decoration = || InputDecoration {
        label_text: Some("Comment".into()),
        helper_text: Some("Any length".into()),
        ..InputDecoration::default()
    };
    let height = |t: &mut Tester| rect_of::<RenderEditable>(t).height();
    let mut one = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            TextField::new(TextEditingController::new()).decoration(decoration()),
        ),
        window(300, 300),
    );
    let line = height(&mut one);
    one.finish();

    let (plain, form) = (TextEditingController::new(), TextEditingController::new());
    let lines = FieldLines::many(3..=5);
    let plain_field = TextField::new(plain.clone())
        .decoration(decoration())
        .lines(lines)
        .boxed();
    let form_field = TextFormField::new(form.clone())
        .decoration(decoration())
        .lines(lines)
        .boxed();
    for (controller, field) in [(plain, plain_field), (form, form_field)] {
        // The page gives the field a loose height, as a column does.
        let page = flui_sdk::widgets::Column::new((field,));
        let mut t = Tester::mount_in(Theme::new(ThemeData::light(), page), window(300, 300));
        assert!((height(&mut t) - 3.0 * line).abs() < 0.5, "three at rest");
        let container = rect_of::<Mounted<RenderDecoratedBox>>(&mut t);
        assert!(container.height() > 4.0 * line, "the label above them");
        tap_at_centre(&mut t, container);
        t.press_keys(&["a", "Enter", "b", "Enter", "Enter", "Enter", "c"]);
        assert_eq!(controller.text(), "a\nb\n\n\nc");
        assert!((height(&mut t) - 5.0 * line).abs() < 0.5, "it grew to five");
        t.finish();
    }
}

/// An anchor given to a `TextField` marks its text: the place that is reported stands where the
/// field inside the decoration draws the word.
pub fn a_text_field_anchors_its_text() {
    use flui_sdk::widgets::{AnchoredText, TextAnchor, TextAnchorObserver};

    let word = TextAnchor::new();
    let told = Rc::new(std::cell::RefCell::new(None));
    let field = TextField::new(TextEditingController::with_text("alpha beta"))
        .decoration(labelled())
        .anchor(&word, AnchoredText::Range(6..10));
    let hears = Rc::clone(&told);
    let page = TextAnchorObserver::new(
        &word,
        move |_ctx, place| *hears.borrow_mut() = place,
        Theme::new(ThemeData::light(), field),
    );
    let mut t = Tester::mount_in(page, window(300, 100));
    let place = told.borrow().clone().expect("the word has a place");
    let to_window = place.to_window.expect("nothing hides it");
    let place = to_window.transform_rect(&place.bounds);
    let fields = t
        .frame()
        .read_all::<RenderEditable, Rect>(|field| field.boxes_for_range(6..10)[0].rect);
    let (geometry, drawn) = &fields[0];
    let drawn = geometry
        .to_window
        .expect("it is placed")
        .transform_rect(drawn);
    assert!(
        (place.left() - drawn.left()).abs() < 0.01
            && (place.bottom() - drawn.bottom()).abs() < 0.01,
        "{place:?}, not {drawn:?}"
    );
    t.finish();
}

/// Neither material field prints what was typed.
pub fn no_debug_output_of_a_field_holds_what_was_typed() {
    use flui_material::TextFormField;

    let controller = TextEditingController::with_text("hunter2");
    let printed: [&dyn std::fmt::Debug; 3] = [
        &TextField::new(controller.clone()).obscure_text(true),
        &TextFormField::new(controller).obscure_text(true),
        &TextFormField::with_initial_value("hunter2").obscure_text(true),
    ];
    for value in printed {
        for text in [format!("{value:?}"), format!("{value:#?}")] {
            assert!(!text.contains("hunter2"), "{text}");
        }
    }
}
