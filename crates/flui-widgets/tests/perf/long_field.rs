//! What a key pressed in a field of many lines costs as its text grows (ADR-0492).

use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_testing::FrameReport;
use flui_testing::perf::Cost;
use flui_testing::scenario::gesture::{Gesture, Keys};
use flui_testing::scenario::{Headless, Target, TestWindow, Tester};
use flui_widgets::{EditableText, FieldLines, Semantics, SizedBox, TextEditingController};

use super::{HEIGHT, WIDTH, baseline};

/// The lines of the short and the long text, a hundred times apart.
const LINES: [usize; 2] = [100, 10_000];

/// The bytes of each line, its break included.
const LINE_BYTES: usize = 16;

/// The keys the window measures.
const KEYS: usize = 8;

/// How many times a key press may copy the whole text: for the controller, whose
/// older text the last frame and the comparison `on_changed` waits for still hold,
/// and for the field's value in the semantics tree. The laid-out text is edited in
/// place.
const COPIES_PER_KEY: usize = 2;

/// Presses [`KEYS`] letters in the middle of a focused field of `lines` lines, one a
/// frame, and returns what they did and cost. A reader of the window's semantics is attached as
/// `mount` says.
fn typing<S>(
    lines: usize,
    mount: impl FnOnce(SizedBox, TestWindow) -> Tester<Headless<S>>,
) -> (FrameReport, Cost)
where
    Headless<S>: Target,
{
    let text = "let value = 10;\n".repeat(lines);
    assert_eq!(text.len(), lines * LINE_BYTES);
    let controller = TextEditingController::with_text(text);
    let focus = FocusNode::with_debug_label("long field");
    let field = EditableText::new(controller.clone(), Rc::clone(&focus))
        .lines(FieldLines::FILL)
        .on_changed(|_, _| {});
    let view = SizedBox::new(WIDTH, HEIGHT).child(field);
    let mut t = mount(view, TestWindow::default());
    let _ = focus.request_focus();
    controller.set_caret_byte_offset(lines / 2 * LINE_BYTES + 5);
    let key = Gesture::new().keys(Keys::new().down("a").up("a")).build();
    // The field scrolls to its caret, and each table a key press grows has grown.
    for _ in 0..3 {
        t.perform(&key);
        t.pump();
    }
    let before = controller.text_len();
    let measured = t.measure(|t| {
        for _ in 0..KEYS {
            t.perform(&key);
            t.pump();
        }
    });
    assert_eq!(
        controller.text_len(),
        before + KEYS,
        "each key wrote a letter"
    );
    t.finish();
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (work, measured.cost())
}

/// A key pressed in a field of 10 000 lines does what it does in one of 100: the
/// same work in every phase and as many allocations, and it copies the whole text
/// [`COPIES_PER_KEY`] times at most. What it lays out and paints is the block of
/// lines it falls in.
#[test]
fn perf_scaling_a_key_in_a_long_field_costs_what_it_does_in_a_short_one() {
    let [(short_work, short), (long_work, long)] =
        LINES.map(|lines| typing(lines, Tester::mount_unobserved));
    let files = baseline::baselines();
    let _held = [
        files.hold_measured("key_in_a_short_field", &short_work.counters(), &short),
        files.hold_measured("key_in_a_long_field", &long_work.counters(), &long),
    ];
    assert_eq!(short_work.counters(), long_work.counters());
    let (short, long) = (short.heap(), long.heap());
    assert_eq!(short.allocations, long.allocations);
    let copied = long.allocated_bytes.saturating_sub(short.allocated_bytes);
    let longer = (LINES[1] - LINES[0]) * LINE_BYTES;
    let allowed = KEYS * COPIES_PER_KEY * longer;
    assert!(
        copied <= allowed as u64,
        "{KEYS} keys asked for {copied} bytes more in a text {longer} bytes longer, over {allowed}"
    );
}

/// How many more allocations a key press may ask for in the long text than in the short one
/// while a reader is attached: the lists of the runs are longer, so each grows a few times more.
const ALLOCATIONS_OF_LONGER_LISTS: u64 = 40;

/// The bytes a key press may ask for with each line more while a reader is attached: the line's
/// text twice, and its run's place in the lists of a tree that is handed over whole. A run said
/// again is over a thousand.
const BYTES_PER_LINE: u64 = 320;

/// With a reader attached, a key pressed in a field of 10 000 lines compares the lines of the
/// block the key falls in with what it published, as in a field of 100: as many nodes are told,
/// and nothing is allocated for a line of another block.
#[test]
fn perf_scaling_a_reader_of_a_long_field_is_told_of_the_edited_block() {
    let [(short_work, short), (long_work, long)] = LINES.map(|lines| {
        typing(lines, |view, window| {
            Tester::mount_in(Semantics::new().label("Notes").child(view), window)
        })
    });
    let told = [&short_work, &long_work].map(|work| work.pipeline.semantics_nodes_updated);
    assert!(told[0] > 0, "the reader is told of a key");
    assert_eq!(told[0], told[1]);
    let keys = KEYS as u64;
    let (short, long) = (short.heap(), long.heap());
    let more = long.allocations.saturating_sub(short.allocations) / keys;
    assert!(
        more <= ALLOCATIONS_OF_LONGER_LISTS,
        "{more} more allocations a key"
    );
    let lines = (LINES[1] - LINES[0]) as u64;
    let bytes = long.allocated_bytes.saturating_sub(short.allocated_bytes) / keys / lines;
    assert!(
        bytes <= BYTES_PER_LINE,
        "{bytes} bytes a key for each line more"
    );
}
