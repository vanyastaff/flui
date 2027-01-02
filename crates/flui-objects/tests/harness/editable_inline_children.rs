//! Rows of `RenderEditable` with children in its text (ADR-0452 §5): how a caret, a selection and
//! a deletion count one, where a child stands in a field that scrolls, and what the field predicts
//! of itself with them.

use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{FieldLines, RenderEditable, RenderTransform};
use flui_painting::styling::Color;
use flui_painting::text_boundaries;
use flui_painting::typography::{PlaceholderSpan, TextPosition, TextStyle};
use flui_painting::{DrawOp, TextLayoutError};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    BoxQueryRun as _, FrameRun, Probe, RenderReads as _, RenderTester, TreeNode, box_node,
    update_render_object,
};
use flui_rendering::traits::RenderBox as _;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition, ViewportOffset as _};
use flui_rendering::{RenderError, RenderUpdateImpact};

use super::inline_children::{CHILDREN, Chip, ChipCalls, near};

/// The bytes of a placeholder's character.
const MARK: usize = PlaceholderSpan::TEXT.len();
const HIGHLIGHT: Color = Color::rgba(0, 0, 255, 64);
/// A field of each kind of line.
fn one_and_many() -> [FieldLines; 2] {
    [FieldLines::ONE, FieldLines::many(..)]
}

/// `parts` as a field's text, with where each `*` of them became a placeholder.
fn marked(parts: &str) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut placeholders = Vec::new();
    for part in parts.chars() {
        if part == '*' {
            placeholders.push(text.len());
            text.push_str(PlaceholderSpan::TEXT);
        } else {
            text.push(part);
        }
    }
    (text, placeholders)
}

/// A field of `parts`, whose caret is as tall as its line.
fn field(parts: &str, lines: FieldLines) -> RenderEditable {
    let (text, placeholders) = marked(parts);
    RenderEditable::new(text, TextStyle::default(), TextDirection::Ltr)
        .with_placeholders(&placeholders)
        .with_caret_height(None)
        .with_lines(lines, None)
}

fn node(field: RenderEditable, chips: Vec<Chip>) -> TreeNode {
    let field = box_node(field).label("field");
    chips
        .into_iter()
        .zip(CHILDREN)
        .fold(field, |field, (chip, label)| {
            field.child(box_node(Chip { label, ..chip }).label(label))
        })
}

fn room(width: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, 1000.0)
}

/// `field` over `chips` in a box at most `width` wide. What it predicts of itself is what it lays
/// out.
fn shown(field: RenderEditable, chips: Vec<Chip>, width: f64) -> FrameRun {
    let mut run = RenderTester::mount(node(field, chips))
        .with_constraints(room(width))
        .with_semantics_enabled()
        .run_frame();
    run.check_predictions()
        .expect("the field predicts the size and the baseline it lays out");
    run
}

fn of_field<R>(run: &impl Probe, read: impl FnOnce(&RenderEditable) -> R) -> R {
    let id = run.id("field");
    read(
        run.pipeline()
            .render_object::<RenderEditable>(id)
            .expect("the field is mounted"),
    )
}

fn set(run: &mut FrameRun, change: impl FnOnce(&mut RenderEditable) -> RenderUpdateImpact) {
    let id = run.id("field");
    update_render_object::<RenderEditable>(run.owner_mut(), id, change);
}

/// Where the child at `label` stands in the window, whose origin is the field's.
fn rect_of(run: &FrameRun, label: &str) -> Rect {
    let geometry = run.geometry::<Chip>(run.id(label));
    let geometry = geometry.expect("the child is a chip");
    geometry.rect().expect("the child is laid out")
}

/// The caret before the byte `at`.
fn caret(run: &FrameRun, at: usize) -> Rect {
    of_field(run, |field| {
        field
            .caret_rect_at(TextPosition::downstream(at))
            .expect("the field is laid out")
    })
}

/// The byte a press at `x`, at the height `y`, puts the caret at.
fn pressed(run: &FrameRun, x: f64, y: f64) -> usize {
    of_field(run, |field| {
        let at = field.position_at_local_offset(Offset::new(x, y));
        at.expect("the field is laid out").offset
    })
}

/// A child is one stop: the caret stands on its two sides, a press on either half of it goes to
/// the nearer one, and an offset inside its character is after it.
#[test]
fn harness_editable_steps_the_caret_over_an_inline_child() {
    for lines in one_and_many() {
        let run = shown(field("ab*cd", lines), vec![Chip::new(40.0, 10.0)], 400.0);
        let chip = rect_of(&run, "c0");
        let (before, after) = (caret(&run, 2), caret(&run, 2 + MARK));
        assert!(near(before.left(), chip.left()), "{lines:?} {before:?}");
        assert!(near(after.left(), chip.right()), "{lines:?} {after:?}");
        for inside in 3..2 + MARK {
            assert_eq!(caret(&run, inside), after, "{lines:?} byte {inside}");
        }
        assert_eq!(pressed(&run, chip.left() + 5.0, 5.0), 2, "{lines:?}");
        assert_eq!(
            pressed(&run, chip.right() - 5.0, 5.0),
            2 + MARK,
            "{lines:?}"
        );
        let word = of_field(&run, |field| {
            field.word_range_at_local_offset(Offset::new(chip.center().x, chip.center().y))
        });
        assert_eq!(word, Some(2..2 + MARK), "{lines:?}: a word of its own");
    }
}

/// A child higher than the text makes its line as high, and the caret on either side of it, and
/// elsewhere on that line, stands as high as the line.
#[test]
fn harness_editable_caret_beside_an_inline_child_has_the_line_height() {
    for lines in one_and_many() {
        let run = shown(field("ab*cd", lines), vec![Chip::new(40.0, 60.0)], 400.0);
        let height = run.box_geometry(run.id("field")).height;
        assert!(height > 60.0, "{lines:?}: {height}, the chip and a descent");
        for at in [0, 2, 2 + MARK, 4 + MARK] {
            let caret = caret(&run, at);
            assert!(
                near(caret.top(), 0.0) && near(caret.height(), height),
                "{lines:?} at {at}: {caret:?} in a line {height} high"
            );
        }
    }
}

/// The caret reaches the end of a text that ends with a child, in view, and stands after it.
#[test]
fn harness_editable_caret_reaches_the_end_after_a_trailing_inline_child() {
    for lines in one_and_many() {
        for width in [400.0, 45.0] {
            let end = 2 + MARK;
            let field = field("ab*", lines).with_caret_byte_offset(end);
            let run = shown(field, vec![Chip::new(40.0, 10.0)], width);
            let (chip, caret) = (rect_of(&run, "c0"), caret(&run, end));
            assert!(near(caret.left(), chip.right()), "{lines:?} in {width}");
            assert!(caret.right() <= width, "{lines:?} in {width}: {caret:?}");
            assert_eq!(
                pressed(&run, chip.right() + 1.0, chip.center().y),
                end,
                "{lines:?}"
            );
        }
    }
}

/// Two children that begin a text are two stops and stand side by side; so do they in a field
/// that holds nothing else.
#[test]
fn harness_editable_steps_over_two_leading_inline_children() {
    for lines in one_and_many() {
        for parts in ["**x", "**"] {
            let chips = vec![Chip::new(20.0, 10.0), Chip::new(30.0, 12.0)];
            let run = shown(field(parts, lines), chips, 400.0);
            let (first, second) = (rect_of(&run, "c0"), rect_of(&run, "c1"));
            let stops = [0, MARK, 2 * MARK].map(|at| caret(&run, at).left());
            let edges = [first.left(), second.left(), second.right()];
            assert!(
                stops
                    .iter()
                    .zip(edges)
                    .all(|(&stop, edge)| near(stop, edge)),
                "{lines:?} {parts}: {stops:?} at {edges:?}"
            );
            assert!(near(first.left(), 0.0) && near(second.left(), 20.0));
        }
    }
}

/// What the last frame draws, by colour in order; the glyphs are black.
fn drawn(run: &FrameRun) -> Vec<(Color, Rect)> {
    let list = run.draw_list();
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, paint } => {
                Some((paint.color, command.transform.transform_rect(rect)))
            }
            DrawOp::Paragraph { .. } => Some((Color::BLACK, Rect::ZERO)),
            _ => None,
        })
        .collect()
}

/// The highlight of a selected child is over what it paints and that of the text behind its
/// glyphs, each once, and the caret is over both.
#[test]
fn harness_editable_selection_shows_over_an_inline_child_with_a_background() {
    for lines in one_and_many() {
        let field = field("ab*cd", lines)
            .with_selection(Some(1..3 + MARK))
            .with_selection_color(HIGHLIGHT)
            .with_caret_byte_offset(3 + MARK)
            .with_caret_color(Color::GREEN)
            .with_show_caret(true);
        let run = shown(field, vec![Chip::new(40.0, 10.0)], 400.0);
        let drawn = drawn(&run);
        let colors: Vec<Color> = drawn.iter().map(|&(color, _)| color).collect();
        assert_eq!(
            colors,
            [
                HIGHLIGHT,
                HIGHLIGHT,
                Color::BLACK,
                Color::RED,
                HIGHLIGHT,
                Color::GREEN
            ],
            "{lines:?}: both sides of the text, the glyphs, the child, its highlight, the caret"
        );
        let (chip, over) = (rect_of(&run, "c0"), drawn[4].1);
        assert!(near(over.left(), chip.left()) && near(over.right(), chip.right()));
        assert!(over.top() <= chip.top() && over.bottom() >= chip.bottom());
        assert!(near(drawn[0].1.right(), over.left()) && near(drawn[1].1.left(), over.right()));
    }

    let unselected = field("ab*cd", FieldLines::ONE)
        .with_selection(Some(0..2))
        .with_selection_color(HIGHLIGHT);
    let run = shown(unselected, vec![Chip::new(40.0, 10.0)], 400.0);
    assert_eq!(run.draw_list().rects_of(HIGHLIGHT).len(), 1, "the text's");
}

/// What a backspace takes before the caret is the child's whole character: without it the text
/// closes up, and the next child stands where this one did.
#[test]
fn harness_editable_backspace_removes_an_inline_child_whole() {
    for lines in one_and_many() {
        let chips = vec![Chip::new(40.0, 10.0), Chip::new(20.0, 10.0)];
        let mut run = shown(field("ab**", lines), chips, 400.0);
        let first = rect_of(&run, "c0");
        let (mut text, _) = marked("ab**");
        let caret_at = 2 + MARK;
        let before = text_boundaries::graphemes(&text)
            .take_while(|cluster| cluster.end <= caret_at)
            .last()
            .expect("a character before the caret");
        assert_eq!(before, 2..2 + MARK);

        text.replace_range(before.clone(), "");
        let removed = run.id("c0");
        assert!(run.owner_mut().remove_render_object(removed) > 0);
        set(&mut run, |field| {
            field.set_text(&text, &[2], &TextStyle::default())
                | field.set_caret_byte_offset(before.start)
        });
        run.pump();
        let second = rect_of(&run, "c1");
        assert!(near(second.left(), first.left()), "{lines:?}: {second:?}");
        assert_eq!(second.width(), 20.0, "{lines:?}: it is the second one");
        assert!(near(caret(&run, 2).left(), first.left()), "{lines:?}");
    }
}

/// Beside a character outside the basic plane the caret, the box of the character and the runs
/// assistive technology reads count the same bytes.
#[test]
fn harness_editable_offsets_agree_beside_a_multi_unit_character() {
    const PLANE: &str = "\u{1F600}";
    let parts = format!("{PLANE}*{PLANE}");
    let at = PLANE.len();
    for lines in one_and_many() {
        let run = shown(field(&parts, lines), vec![Chip::new(40.0, 10.0)], 400.0);
        let chip = rect_of(&run, "c0");
        let own = of_field(&run, |field| field.local_rect_for_range(at..at + MARK));
        let own = own.expect("the character has a box");
        assert!(near(own.left(), chip.left()) && near(own.right(), chip.right()));
        assert!(near(caret(&run, at).left(), chip.left()), "{lines:?}");
        assert!(near(caret(&run, at + MARK).left(), chip.right()));

        let owner = run.owner().semantics_owner().expect("semantics is on");
        let root = owner.root().expect("the field forms a node");
        let content = owner
            .get(root)
            .and_then(|node| node.config().text_content());
        let runs = content.expect("the field publishes its text").runs();
        let bytes: Vec<_> = runs.map(|run| run.byte_range()).collect();
        assert_eq!(bytes.first().map(|run| run.start), Some(0), "{lines:?}");
        assert_eq!(
            bytes.last().map(|run| run.end),
            Some(2 * PLANE.len() + MARK),
            "{lines:?}: {bytes:?}"
        );
    }
}

/// Which children are painted in view, hit where they stand, and read.
fn in_view(run: &FrameRun, label: &str) -> [bool; 3] {
    let field = Rect::from_origin_size(
        flui_foundation::geometry::Point::ZERO,
        run.box_geometry(run.id("field")),
    );
    let chip = rect_of(run, label);
    let seen = chip.intersect(&field).filter(|seen| !seen.is_empty());
    let painted = run.draw_list().rects_of(Color::RED);
    assert!(
        seen.is_none() || painted.contains(&chip),
        "{label} is painted where it stands, {chip:?}: {painted:?}"
    );
    let owner = run.owner().semantics_owner().expect("semantics is on");
    let mut pending: Vec<_> = owner.root().into_iter().collect();
    let mut read = false;
    while let Some(id) = pending.pop() {
        let node = owner.get(id).expect("a node under a live one is live");
        if node.label() == Some(label) {
            let bounds = owner.tree().window_rect(id);
            assert_eq!(bounds, seen, "{label} is read where it is seen");
            read = true;
        }
        pending.extend(node.children());
    }
    let hit = run.hit(chip.center().x, chip.center().y);
    [seen.is_some(), hit.contains(&run.id(label)), read]
}

const SEEN: [bool; 3] = [true; 3];
const GONE: [bool; 3] = [false; 3];

/// A child moves with the text it stands in when the field scrolls, and one scrolled out of the
/// field is not painted, hit or read: along a line by the caret, and down the lines
/// by whoever moves the position, where a scroll lays nothing out.
#[test]
fn harness_editable_moves_and_clips_an_inline_child_with_its_scroll() {
    let chips = || vec![Chip::new(30.0, 10.0), Chip::new(30.0, 10.0)];
    let words = "some words between the two";
    let text = format!("*{words}*");
    let in_line = chips();
    let chip_calls: Vec<_> = in_line.iter().map(Chip::chip_calls).collect();
    let mut run = shown(field(&text, FieldLines::ONE), in_line, 100.0);
    assert_eq!([in_view(&run, "c0"), in_view(&run, "c1")], [SEEN, GONE]);
    let painted = |chip_calls: &[Rc<ChipCalls>]| -> Vec<bool> {
        chip_calls
            .iter()
            .map(|chip_calls| chip_calls.paints.take() > 0)
            .collect()
    };
    assert_eq!(painted(&chip_calls), [true, false]);
    let end = 2 * MARK + words.len();
    set(&mut run, |field| field.set_caret_byte_offset(end));
    run.pump();
    assert_eq!([in_view(&run, "c0"), in_view(&run, "c1")], [GONE, SEEN]);
    assert_eq!(painted(&chip_calls), [false, true]);
    let chip = rect_of(&run, "c1");
    assert!(
        near(chip.right(), caret(&run, end).left()),
        "beside the caret"
    );

    let (position, writer) = ScrollPosition::with_writer(0.0);
    let chips = chips();
    let chip_calls: Vec<_> = chips.iter().map(Chip::chip_calls).collect();
    let text = "*one\ntwo\nthree\nfour\nfive*";
    let field = field(text, FieldLines::many(2..=2))
        .with_lines(FieldLines::many(2..=2), Some(position.clone()));
    let mut run = shown(field, chips, 400.0);
    assert_eq!([in_view(&run, "c0"), in_view(&run, "c1")], [SEEN, GONE]);
    assert_eq!(painted(&chip_calls), [true, false]);
    let top = rect_of(&run, "c1").top();
    let laid_out = || -> Vec<usize> {
        chip_calls
            .iter()
            .map(|chip_calls| chip_calls.layouts.get())
            .collect()
    };
    let before = laid_out();
    let furthest = position.max_scroll_extent();
    writer.set_pixels(furthest, OffsetWriteCause::Programmatic);
    run.pump();
    assert_eq!([in_view(&run, "c0"), in_view(&run, "c1")], [GONE, SEEN]);
    assert_eq!(painted(&chip_calls), [false, true]);
    assert!(near(rect_of(&run, "c1").top(), top - furthest));
    assert_eq!(laid_out(), before, "a scroll lays no child out");
}

/// A child scrolled out of the field takes no press on what of it reaches outside its box, as it
/// paints none of it, and takes one there while its box is in view.
#[test]
fn harness_editable_child_scrolled_out_takes_no_press_it_reaches_for() {
    let words = "some words that fill a field of this width";
    let moved = Chip::new(30.0, 10.0);
    let chip_calls = moved.chip_calls();
    let field = box_node(field(&format!("*{words}"), FieldLines::ONE))
        .label("field")
        .child(
            box_node(Mounted::new(RenderTransform::translate(50.0, 0.0)))
                .child(box_node(moved).label("c0")),
        );
    let mut run = RenderTester::mount(field)
        .with_constraints(room(100.0))
        .run_frame();
    let reached = |run: &FrameRun| {
        let at = rect_of(run, "c0").center();
        let field = Rect::from_origin_size(
            flui_foundation::geometry::Point::ZERO,
            run.box_geometry(run.id("field")),
        );
        assert!(field.contains(at), "{at:?} is in the field");
        run.hit(at.x, at.y).contains(&run.id("c0"))
    };
    assert!(reached(&run), "in view");
    assert!(chip_calls.paints.take() > 0);

    let (position, writer) = ScrollPosition::with_writer(0.0);
    set(&mut run, |field| {
        field.set_lines(FieldLines::ONE, Some(position))
    });
    run.pump();
    chip_calls.paints.take();
    writer.set_pixels(35.0, OffsetWriteCause::Programmatic);
    run.pump();
    assert_eq!(chip_calls.paints.take(), 0);
    assert!(!reached(&run), "scrolled out");
}

/// A field of one line shares its scroll as one of many does: whoever holds the position moves the
/// text without a layout, a layout that changes neither the caret nor the text leaves a caret that
/// was scrolled out of view where it is and keeps one in view there, and a caret that moves is
/// shown again. A position of one axis is not taken for one of the other.
#[test]
fn harness_editable_of_one_line_scrolls_through_a_position_it_shares() {
    let words = "some words between the two";
    let text = format!("*{words}*");
    let end = 2 * MARK + words.len();
    let chips = || vec![Chip::new(30.0, 10.0), Chip::new(30.0, 10.0)];
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let chips = chips();
    let chip_calls = chips[0].chip_calls();
    let field = field(&text, FieldLines::ONE).with_lines(FieldLines::ONE, Some(position.clone()));
    let mut run = shown(field, chips, 100.0);
    set(&mut run, |field| field.set_caret_byte_offset(end));
    run.pump();
    let furthest = position.max_scroll_extent();
    assert!(furthest > 30.0 && near(position.pixels(), furthest));

    let before = chip_calls.layouts.get();
    writer.set_pixels(0.0, OffsetWriteCause::Programmatic);
    run.pump();
    assert_eq!([in_view(&run, "c0"), in_view(&run, "c1")], [SEEN, GONE]);
    assert_eq!(
        chip_calls.layouts.get(),
        before,
        "a scroll lays no child out"
    );

    // Another layout, of the same text and caret.
    set(&mut run, |field| {
        field.set_caret_size(2.0, Some(9.0)) | RenderUpdateImpact::LAYOUT
    });
    run.pump();
    assert_eq!(position.pixels(), 0.0, "the caret was out of view");
    set(&mut run, |field| {
        field.set_reveals_caret(false) | field.set_reveals_caret(true)
    });
    run.pump();
    let furthest = position.max_scroll_extent();
    assert!(near(position.pixels(), furthest), "it takes input again");

    set(&mut run, |field| {
        field.set_reveals_caret(false)
            | field.set_lines(FieldLines::many(1..=1), Some(position.clone()))
    });
    run.pump();
    assert_eq!(
        position.pixels(),
        0.0,
        "an offset along the line is none down"
    );
    assert!(position.max_scroll_extent() > 0.0);
}

/// In a field of many lines a child stands in its line, goes to the next one where its line has
/// no room for it, and moves with a line put in before it; one that changes its size moves what
/// is after it. The field that stops showing many lines shows the same children on one.
#[test]
fn harness_editable_places_an_inline_child_in_a_field_of_many_lines() {
    let chips = vec![Chip::new(40.0, 10.0), Chip::new(20.0, 10.0)];
    let mut run = shown(field("one\ntwo*\n*", FieldLines::many(..)), chips, 400.0);
    let line = |run: &FrameRun, at: usize| caret(run, at);
    let two = line(&run, 4);
    let (first, second) = (rect_of(&run, "c0"), rect_of(&run, "c1"));
    assert!(first.top() >= two.top() && first.bottom() <= two.bottom());
    assert!(second.top() >= two.bottom() && near(second.left(), 0.0));

    let (text, placeholders) = marked("one\nand\ntwo*\n*");
    set(&mut run, |field| {
        field.set_text(&text, &placeholders, &TextStyle::default())
    });
    run.pump();
    let moved = rect_of(&run, "c0");
    assert!(near(moved.top(), first.top() + two.height()), "{moved:?}");
    assert!(near(moved.left(), first.left()));

    let child = run.id("c0");
    run.advance_layout::<Chip>(child, |chip| chip.size.height = 50.0);
    let grown = rect_of(&run, "c1");
    assert!(
        grown.top() > moved.top() + 50.0 - 1.0,
        "below the grown line: {grown:?}"
    );

    set(&mut run, |field| field.set_lines(FieldLines::ONE, None));
    run.pump();
    let shows = |slot| {
        of_field(&run, |field| {
            field.visits_child_for_semantics(slot, Size::ZERO)
        })
    };
    assert_eq!([shows(0), shows(1)], [false, false], "past the first break");

    let run = shown(
        field("words*", FieldLines::many(..)),
        vec![Chip::new(40.0, 10.0)],
        70.0,
    );
    let chip = rect_of(&run, "c0");
    assert!(
        near(chip.left(), 0.0) && chip.top() > 0.0,
        "it wraps: {chip:?}"
    );
}

/// A child that takes all it may is as wide as its lines may be: the field less the room for its
/// caret where the lines break, and the field where they do not.
#[test]
fn harness_editable_bounds_an_expanding_child_by_the_fields_width() {
    let caret_room = 1.0 + 1.0;
    for (lines, widest) in [
        (FieldLines::ONE, 100.0),
        (FieldLines::many(..), 100.0 - caret_room),
    ] {
        let chip = Chip::new(5000.0, 10.0);
        let chip_calls = chip.chip_calls();
        let run = shown(field("a*", lines), vec![chip], 100.0);
        assert_eq!(
            chip_calls.under.get(),
            Some(BoxConstraints::new(0.0, widest, 0.0, f64::INFINITY)),
            "{lines:?}"
        );
        assert_eq!(rect_of(&run, "c0").width(), widest, "{lines:?}");
        assert_eq!(run.box_geometry(run.id("field")).width, 100.0, "{lines:?}");
    }
}

/// A chip stands on the baseline of the words with its own; a field with one asks for its dry
/// size, its intrinsic widths and heights with the children in it.
#[test]
fn harness_editable_measures_itself_with_its_inline_children() {
    let bare = |run: &mut FrameRun| {
        let id = run.id("field");
        [
            run.min_intrinsic_width(id, f64::INFINITY),
            run.max_intrinsic_width(id, f64::INFINITY),
            run.max_intrinsic_height(id, 200.0),
        ]
    };
    for lines in one_and_many() {
        let chip = Chip {
            least: 25.0,
            ..Chip::new(60.0, 80.0).with_baseline(70.0)
        };
        let mut with = shown(field("a *", lines), vec![chip], 200.0);
        let mut words = shown(field("a ", lines), Vec::new(), 200.0);
        let ([min, max, height], [_, words_max, words_height]) =
            (bare(&mut with), bare(&mut words));
        assert!(near(min, 25.0 + 2.0), "{lines:?}: {min}, the child's least");
        assert!(max > words_max + 55.0, "{lines:?}: {max} over {words_max}");
        assert!(height >= 80.0 && words_height < 40.0, "{lines:?}: {height}");
        assert_eq!(height, with.box_geometry(with.id("field")).height);
        let baseline = of_field(&with, |field| {
            field
                .compute_distance_to_actual_baseline(
                    flui_rendering::traits::TextBaseline::Alphabetic,
                )
                .expect("the field answers")
                .expect("the field has a baseline")
        });
        assert!(
            near(rect_of(&with, "c0").top() + 70.0, baseline),
            "{lines:?}"
        );
    }
}

/// Another number of children than placeholders fails the layout with both numbers, also where an
/// offset names no placeholder's character, and after a failed layout no child is shown.
#[test]
fn harness_editable_refuses_children_that_differ_from_its_placeholders() {
    for lines in one_and_many() {
        let mut run = shown(field("a*", lines), vec![Chip::new(20.0, 10.0)], 400.0);
        assert_eq!(in_view(&run, "c0"), SEEN, "premise");
        let (text, placeholders) = marked("a**");
        for (offsets, measured) in [
            (placeholders.as_slice(), 2),
            (&[], 0),
            (&[0], 0),
            (&[2], 0),
            (&[4, 1], 0),
            (&[1, 90], 0),
        ] {
            set(&mut run, |field| {
                field.set_text(&text, offsets, &TextStyle::default())
            });
            let refused = run.try_pump().map(|_| ());
            assert!(
                matches!(
                    refused,
                    Err(RenderError::TextLayout(TextLayoutError::PlaceholderCount {
                        measured: said,
                        supplied: 1,
                    })) if said == measured
                ),
                "{lines:?} {offsets:?}: {refused:?}"
            );
            let shows = of_field(&run, |field| {
                field.visits_child_for_semantics(0, Size::ZERO)
            });
            assert!(!shows, "{lines:?} {offsets:?}");
        }
        set(&mut run, |field| {
            field.set_text(&text, &[4], &TextStyle::default())
        });
        run.pump();
        assert_eq!(in_view(&run, "c0"), SEEN, "{lines:?}: a layout succeeded");
    }
}

/// A child whose layout panicked gave the field no size: the text shows without it, and it is
/// back in the frame it recovers in.
#[test]
fn harness_editable_shows_no_child_whose_layout_failed() {
    let chip = Chip::new(20.0, 10.0);
    let panics = Rc::clone(&chip.panics);
    let mut run = shown(field("a*", FieldLines::ONE), vec![chip], 400.0);
    let child = run.id("c0");
    let shows =
        |run: &FrameRun| of_field(run, |field| field.visits_child_for_semantics(0, Size::ZERO));
    panics.set(true);
    run.update::<Chip>(child, |chip| chip.size.width = 30.0);
    let _: Result<_, RenderError> = run.try_pump();
    assert!(!shows(&run), "its size was a stand-in");
    panics.set(false);
    run.update::<Chip>(child, |chip| chip.size.width = 40.0);
    run.pump();
    assert!(shows(&run));
    assert_eq!(rect_of(&run, "c0").width(), 40.0);
}
