//! A text field's runs and selection, read the way assistive technology reads
//! them (ADR-0204, semantics-model R12 and R14).

use std::rc::Rc;
use std::sync::Arc;

use accesskit::{Action, ActionData, ActionRequest, NodeId, TextPosition, TextSelection, TreeId};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_semantics::{
    ActionCall, ActionDecodeError, MAX_RUN_CHARACTERS, SemanticsAnchor, SemanticsConfiguration,
    SemanticsDiagnostic, SemanticsIdentitySource, SemanticsNode, SemanticsRegionId, SemanticsRole,
    SemanticsTree, TextBlock, TextContent, TextRun, TextRunError, TextRunParts, TextRunPosition,
    TextRunSelection, TreeUpdate, tree_to_update,
};
use std::cell::RefCell;

use crate::fixture::{Fixture, render_id};

/// A run of `text` from byte `start` on `line`, each character one `char`
/// ten pixels wide, words starting after spaces.
fn run(text: &str, start: usize, line: usize, direction: TextDirection) -> TextRun {
    let mut parts = TextRunParts::new(
        text,
        start,
        line,
        direction,
        Rect::from_ltwh(
            0.0,
            20.0 * line as f64,
            10.0 * text.chars().count() as f64,
            20.0,
        ),
    );
    let mut previous_space = true;
    for (index, character) in text.chars().enumerate() {
        parts
            .character_lengths
            .push(u8::try_from(character.len_utf8()).expect("a char is at most 4 bytes"));
        parts.character_positions.push(10.0 * index as f32);
        parts.character_widths.push(10.0);
        if previous_space && !character.is_whitespace() {
            parts
                .word_starts
                .push(u8::try_from(index).expect("fixture runs are short"));
        }
        previous_space = character.is_whitespace();
    }
    TextRun::try_new(parts).expect("a fixture run is well formed")
}

fn identities(source: &mut SemanticsIdentitySource, count: usize) -> Vec<SemanticsRegionId> {
    source
        .allocate(count)
        .expect("a fresh source has identities")
}

/// A window (node 1) holding text fields 2 and 3, each configured by its
/// closure, published once; the updates the owner delivered.
fn fields(
    first: impl FnOnce(&mut flui_semantics::SemanticsConfiguration),
    second: impl FnOnce(&mut flui_semantics::SemanticsConfiguration),
) -> (Fixture, Rc<RefCell<Vec<TreeUpdate>>>) {
    let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
    let sink = Rc::clone(&received);
    let mut fixture = Fixture::new();
    fixture.owner = flui_semantics::SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
        sink.borrow_mut().push(update.clone());
    }));
    fixture
        .add(None, 1, (0.0, 0.0, 400.0, 200.0), |c| c.set_label("Window"))
        .add(Some(1), 2, (10.0, 10.0, 300.0, 40.0), |c| {
            c.set_role(SemanticsRole::TextInput);
            first(c);
        })
        .add(Some(1), 3, (10.0, 60.0, 300.0, 40.0), |c| {
            c.set_role(SemanticsRole::TextInput);
            second(c);
        })
        .flush();
    (fixture, received)
}

fn field_id(index: u32) -> NodeId {
    NodeId(flui_semantics::AccessibilityNodeId::from(render_id(index, 5)).as_u64())
}

/// A field's value and its runs, with `selection`, published under fresh
/// identities.
fn content(
    source: &mut SemanticsIdentitySource,
    runs: Vec<TextRun>,
    selection: Option<TextRunSelection>,
) -> (TextContent, Vec<SemanticsRegionId>) {
    let ids = identities(source, runs.len());
    let mut content = TextContent::try_new(runs).expect("fixture runs are contiguous");
    if let Some(selection) = selection {
        content = content
            .with_selection(selection)
            .expect("the fixture selection lies in the runs");
    }
    (
        content
            .with_run_identities(vec![ids.clone().into()])
            .expect("one identity per run"),
        ids,
    )
}

/// A two-line field reads by character, word and line through
/// `accesskit_consumer`, and its caret is where the editor put it.
#[test]
fn a_field_reads_by_character_word_and_line() {
    let mut source = SemanticsIdentitySource::default();
    let (text, _) = content(
        &mut source,
        vec![
            run("Hello world\n", 0, 0, TextDirection::Ltr),
            run("Bye", 12, 1, TextDirection::Ltr),
        ],
        Some(TextRunSelection::collapsed(TextRunPosition::new(0, 5))),
    );
    let (_fixture, received) = fields(
        |c| {
            c.set_value("Hello world\nBye");
            c.set_text_content(text);
        },
        |_| {},
    );
    let tree = accesskit_consumer::Tree::new(received.borrow()[0].clone(), true);
    let field = tree
        .state()
        .node_by_tree_local_id(field_id(2), TreeId::ROOT)
        .expect("the field is published");
    assert!(field.supports_text_ranges());
    assert_eq!(field.document_range().text(), "Hello world\nBye");
    let caret = field.text_selection_focus().expect("the field has a caret");
    assert_eq!(caret.to_global_usv_index(), 5);
    assert_eq!(
        field
            .document_start()
            .forward_to_word_start()
            .to_global_usv_index(),
        6,
        "the second word starts after the space"
    );
    assert_eq!(
        field
            .line_range_from_index(1)
            .expect("a second line")
            .text(),
        "Bye"
    );
}

/// A field put into a space of its own keeps the place of its rect, of the
/// rect a reveal scrolls to and of its runs in the window.
#[test]
fn a_field_in_a_space_of_its_own_lies_where_it_lay() {
    let [in_the_window, in_its_own] = [Offset::ZERO, Offset::new(30.0, -400.0)].map(|space| {
        let mut source = SemanticsIdentitySource::default();
        let runs = vec![run("Hello", 0, 0, TextDirection::Ltr)];
        let (text, _) = content(&mut source, runs, None);
        let mut field = SemanticsNode::new().with_source_render_id(render_id(2, 5));
        field.set_rect(Rect::from_ltwh(10.0, 10.0, 300.0, 40.0));
        field.set_reveal_rect(Rect::from_ltwh(10.0, -90.0, 300.0, 140.0));
        field.config_mut().set_role(SemanticsRole::TextInput);
        field.config_mut().set_value("Hello");
        field.config_mut().set_text_content(text);
        field.enter_space(space);
        field.set_origin(space);

        let mut tree = SemanticsTree::new();
        let field = tree.insert(field);
        let window = SemanticsNode::new().with_source_render_id(render_id(1, 5));
        let window = tree.insert_over(window, &[field]);
        tree.set_root(Some(window));
        let update = tree_to_update(&tree, None).expect("the tree has a root");
        let consumer = accesskit_consumer::Tree::new(update, true);
        let boxes = consumer
            .state()
            .node_by_tree_local_id(field_id(2), TreeId::ROOT)
            .expect("the field is published")
            .document_range()
            .bounding_boxes();
        (
            tree.window_rect(field),
            tree.window_reveal_rect(field),
            boxes,
        )
    });
    assert_eq!(in_the_window.2.len(), 1, "one run is one box");
    assert_eq!(in_the_window, in_its_own);
}

/// Runs of one line link to each other, so a change of direction inside a
/// line is not read as a line break.
#[test]
fn a_direction_change_inside_a_line_reads_as_one_line() {
    let mut source = SemanticsIdentitySource::default();
    let (text, _) = content(
        &mut source,
        vec![
            run("abc ", 0, 0, TextDirection::Ltr),
            run("אבג", 4, 0, TextDirection::Rtl),
        ],
        None,
    );
    let (_fixture, received) = fields(
        |c| {
            c.set_value("abc אבג");
            c.set_text_content(text);
        },
        |_| {},
    );
    let tree = accesskit_consumer::Tree::new(received.borrow()[0].clone(), true);
    let field = tree
        .state()
        .node_by_tree_local_id(field_id(2), TreeId::ROOT)
        .expect("the field is published");
    assert_eq!(
        field.line_range_from_index(0).expect("one line").text(),
        "abc אבג"
    );
    assert!(field.line_range_from_index(1).is_none(), "and only one");
}

fn select(field: u32, anchor: (NodeId, usize), focus: (NodeId, usize)) -> ActionRequest {
    ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node: field_id(field),
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor: TextPosition {
                node: anchor.0,
                character_index: anchor.1,
            },
            focus: TextPosition {
                node: focus.0,
                character_index: focus.1,
            },
        })),
    }
}

/// A selection reads into bytes of the field's value when both ends lie in
/// its current runs, and is refused when an end lies in another field's run,
/// in a run the field no longer publishes, or past a run's end. A request on
/// a run goes to its field.
#[test]
fn a_selection_is_read_only_from_the_fields_own_runs() {
    let mut source = SemanticsIdentitySource::default();
    let (first, first_ids) = content(
        &mut source,
        vec![
            run("añb\n", 0, 0, TextDirection::Ltr),
            run("cd", 5, 1, TextDirection::Ltr),
        ],
        None,
    );
    let (second, second_ids) = content(
        &mut source,
        vec![run("xyz", 0, 0, TextDirection::Ltr)],
        None,
    );
    let stale = identities(&mut source, 1)[0];
    let (fixture, _) = fields(
        |c| {
            c.set_value("añb\ncd");
            c.set_text_content(first);
            c.add_action(
                flui_semantics::SemanticsAction::SetTextSelection,
                flui_semantics::SemanticsActionHandler::new(|_| {}),
            );
        },
        |c| {
            c.set_value("xyz");
            c.set_text_content(second);
        },
    );
    let node = |id: SemanticsRegionId| NodeId(id.accessibility_id().as_u64());
    let field = flui_semantics::AccessibilityNodeId::from(render_id(2, 5));

    let decoded = fixture
        .owner
        .semantics_action_request_for(&select(2, (node(first_ids[0]), 2), (node(first_ids[1]), 1)))
        .expect("both ends lie in the field's runs");
    assert_eq!(decoded.node_id, field);
    assert_eq!(
        decoded.call,
        ActionCall::SetTextSelection(flui_semantics::TextSelection {
            anchor: 3,
            focus: 6
        }),
        "positions read as bytes: `ñ` is two"
    );

    for (case, request) in [
        (
            "an end in another field",
            select(2, (node(first_ids[0]), 0), (node(second_ids[0]), 1)),
        ),
        (
            "an end in a run no longer published",
            select(2, (node(first_ids[0]), 0), (node(stale), 0)),
        ),
        (
            "an end past its run",
            select(2, (node(first_ids[1]), 3), (node(first_ids[1]), 0)),
        ),
    ] {
        assert_eq!(
            fixture.owner.semantics_action_request_for(&request),
            Err(ActionDecodeError::InvalidTextPosition { node_id: field }),
            "{case}"
        );
    }

    let on_run = ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: node(first_ids[1]),
        data: None,
    };
    assert_eq!(
        fixture
            .owner
            .semantics_action_request_for(&on_run)
            .expect("a run's request decodes")
            .node_id,
        field,
        "a request on a run goes to its field"
    );
}

/// Content without identities, as when the identity space is exhausted,
/// publishes the field without runs or selection, and is reported.
#[test]
fn runs_without_identities_are_withheld_and_reported() {
    let text = TextContent::try_new(vec![run("Hi", 0, 0, TextDirection::Ltr)])
        .expect("one run")
        .with_selection(TextRunSelection::collapsed(TextRunPosition::new(0, 2)))
        .expect("the end of the run");
    let (mut fixture, received) = fields(
        |c| {
            c.set_value("Hi");
            c.set_text_content(text);
        },
        |_| {},
    );
    let update = received.borrow()[0].clone();
    let (_, field) = update
        .nodes
        .iter()
        .find(|(id, _)| *id == field_id(2))
        .expect("the field is published");
    assert!(field.children().is_empty(), "no runs");
    assert!(field.text_selection().is_none(), "and no selection");
    assert_eq!(field.value(), Some("Hi"), "the value still reads");
    let field = flui_semantics::AccessibilityNodeId::from(render_id(2, 5));
    assert!(
        fixture
            .owner
            .take_diagnostics()
            .iter()
            .any(|diagnostic| matches!(
                diagnostic,
                SemanticsDiagnostic::TextRunsWithheld(withheld) if withheld.node == field
            )),
        "the withheld runs are reported"
    );
}

/// A run is checked against AccessKit's model before it is published.
#[test]
fn a_run_is_checked_against_accesskits_model() {
    let parts = |text: &str, lengths: Vec<u8>| {
        let count = lengths.len();
        let mut parts = TextRunParts::new(text, 0, 0, TextDirection::Ltr, Rect::ZERO);
        parts.character_lengths = lengths;
        parts.character_positions = vec![0.0; count];
        parts.character_widths = vec![0.0; count];
        parts
    };
    let full = "a".repeat(MAX_RUN_CHARACTERS);
    assert!(TextRun::try_new(parts(&full, vec![1; MAX_RUN_CHARACTERS])).is_ok());
    // A cluster longer than 255 bytes is several characters split on `char`
    // boundaries, and they count toward the limit.
    let long_cluster = format!("{}{}", "a".repeat(MAX_RUN_CHARACTERS - 2), "é".repeat(150));
    let mut lengths = vec![1; MAX_RUN_CHARACTERS - 2];
    lengths.extend([200, 100]);
    assert!(TextRun::try_new(parts(&long_cluster, lengths)).is_ok());

    let mut misaligned = parts("ab", vec![1, 1]);
    misaligned.word_starts = vec![1, 1];
    let mut unfinished = parts("ab", vec![1, 1]);
    unfinished.character_widths = vec![f32::NAN, 1.0];
    for (case, candidate, expected) in [
        (
            "past the limit",
            parts(&format!("{full}a"), vec![1; MAX_RUN_CHARACTERS + 1]),
            TextRunError::TooManyCharacters {
                count: MAX_RUN_CHARACTERS + 1,
            },
        ),
        (
            "inside a char",
            parts("é", vec![1, 1]),
            TextRunError::SplitsCharacter { character: 0 },
        ),
        (
            "short of the text",
            parts("abc", vec![1, 1]),
            TextRunError::LengthsDoNotCoverText {
                lengths: 2,
                text: 3,
            },
        ),
        (
            "a repeated word start",
            misaligned,
            TextRunError::InvalidWordStart { index: 1 },
        ),
        (
            "a width that is not finite",
            unfinished,
            TextRunError::NonFiniteGeometry,
        ),
    ] {
        assert_eq!(TextRun::try_new(candidate), Err(expected), "{case}");
    }

    assert_eq!(
        TextContent::try_new(vec![
            run("ab", 0, 0, TextDirection::Ltr),
            run("d", 3, 0, TextDirection::Ltr)
        ]),
        Err(TextRunError::RunsNotContiguous { run: 1 })
    );
    assert_eq!(
        TextContent::try_new(vec![
            run("ab", 0, 1, TextDirection::Ltr),
            run("c", 2, 0, TextDirection::Ltr)
        ]),
        Err(TextRunError::LinesDecrease { run: 1 })
    );
    assert_eq!(TextContent::try_new(Vec::new()), Err(TextRunError::NoRuns));
}

/// A document lists a text nested in another after the text that holds it, and before the next
/// text beside that one; a document nested in the outer one keeps its own.
#[test]
fn a_document_lists_a_text_nested_in_a_text_after_it() {
    let mut source = SemanticsIdentitySource::default();
    let anchors: [SemanticsAnchor; 4] = std::array::from_fn(|_| SemanticsAnchor::new());
    let mut fixture = Fixture::new();
    let document = |c: &mut SemanticsConfiguration| {
        c.set_merge_boundary(true);
        c.add_action(
            flui_semantics::SemanticsAction::SetTextSelection,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
    };
    fixture
        .add(None, 1, (0.0, 0.0, 400.0, 200.0), |c| c.set_label("Window"))
        .add(Some(1), 2, (0.0, 0.0, 400.0, 200.0), document);
    let mut add_text = |parent: u32, index: u32, anchor: usize| {
        let (text, _) = content(
            &mut source,
            vec![run("abc", 0, 0, TextDirection::Ltr)],
            None,
        );
        fixture.add(Some(parent), index, (0.0, 0.0, 30.0, 20.0), |c| {
            c.set_text_content(text);
            c.add_anchor(anchors[anchor].clone());
        });
    };
    add_text(2, 3, 0);
    add_text(3, 4, 1);
    add_text(2, 5, 2);
    fixture.add(Some(3), 6, (0.0, 0.0, 30.0, 20.0), document);
    let (text, _) = content(
        &mut source,
        vec![run("abc", 0, 0, TextDirection::Ltr)],
        None,
    );
    fixture
        .add(Some(6), 7, (0.0, 0.0, 30.0, 20.0), |c| {
            c.set_text_content(text);
            c.add_anchor(anchors[3].clone());
        })
        .flush();

    let position = |anchor: &SemanticsAnchor| anchors.iter().position(|known| known == anchor);
    let read = |of: usize| -> Vec<Option<usize>> {
        fixture
            .owner
            .document_texts(&anchors[of])
            .expect("a document holds the text")
            .iter()
            .map(position)
            .collect()
    };
    for of in 0..3 {
        assert_eq!(read(of), [Some(0), Some(1), Some(2)], "asked for text {of}");
    }
    assert_eq!(read(3), [Some(3)], "the document nested in the first text");
}

/// A block of `lines`, each a run.
fn block(lines: &[&str]) -> TextBlock {
    let mut start = 0;
    let runs = lines
        .iter()
        .enumerate()
        .map(|(line, text)| {
            let run = run(text, start, line, TextDirection::Ltr);
            start += text.len();
            run
        })
        .collect();
    TextBlock::try_new(runs).expect("fixture lines are contiguous")
}

/// The text of `blocks` one below the other, published under `ids`, a list a block.
fn text_of(
    blocks: &[TextBlock],
    ids: &[Arc<[SemanticsRegionId]>],
    selection: TextRunPosition,
) -> TextContent {
    let mut line = 0;
    let placed = blocks.iter().map(|block| {
        let at = Offset::new(0.0, 20.0 * line as f64);
        line += block.run_count();
        (block.clone(), at)
    });
    TextContent::of_blocks(placed)
        .and_then(|text| text.with_selection(TextRunSelection::collapsed(selection)))
        .and_then(|text| text.with_run_identities(ids.to_vec()))
        .expect("the fixture's blocks are one text")
}

/// The ids of the runs in the last update `received` holds, sorted.
fn told(received: &Rc<RefCell<Vec<TreeUpdate>>>) -> Vec<u64> {
    let received = received.borrow();
    let last = received.last().expect("an update was published");
    let mut ids: Vec<u64> = last
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == accesskit::Role::TextRun)
        .map(|(id, _)| id.0)
        .collect();
    ids.sort_unstable();
    ids
}

/// The published ids of `runs`, sorted.
fn published<'a>(runs: impl IntoIterator<Item = &'a SemanticsRegionId>) -> Vec<u64> {
    let runs = runs.into_iter();
    let mut ids: Vec<u64> = runs.map(|id| id.accessibility_id().as_u64()).collect();
    ids.sort_unstable();
    ids
}

/// An edit tells of the runs it changed and of the ones it moved, wherever the blocks are cut.
#[test]
fn an_edit_tells_of_the_runs_it_changed_and_of_the_ones_it_moved() {
    let mut source = SemanticsIdentitySource::default();
    let blocks = [
        block(&["one\n", "two\n"]),
        block(&["six\n", "ten\n"]),
        block(&["end"]),
    ];
    let ids: Vec<Arc<[SemanticsRegionId]>> = blocks
        .iter()
        .map(|block| identities(&mut source, block.run_count()).into())
        .collect();
    let caret = TextRunPosition::new(2, 0);
    let first = text_of(&blocks, &ids, caret);
    let (mut fixture, received) = fields(|c| c.set_text_content(first), |_| {});

    // A letter in the middle block, which moves nothing.
    let [above, _, below] = blocks;
    let blocks = [above.clone(), block(&["silx\n", "ten\n"]), below.clone()];
    let edited = text_of(&blocks, &ids, caret);
    fixture
        .rebuild(2, &[], |c| c.set_text_content(edited))
        .flush();
    assert_eq!(told(&received), published([&ids[1][0]]));

    // A line more in it moves the last block down, and the first stands.
    let blocks = [above, block(&["si\n", "x\n", "ten\n"]), below];
    let added = identities(&mut source, 1)[0];
    let longer_ids = [
        Arc::clone(&ids[0]),
        [ids[1][0], added, ids[1][1]].into(),
        Arc::clone(&ids[2]),
    ];
    let longer = text_of(&blocks, &longer_ids, caret);
    fixture
        .rebuild(2, &[], |c| c.set_text_content(longer))
        .flush();
    assert_eq!(
        told(&received),
        published([&ids[1][0], &added, &ids[1][1], &ids[2][0]])
    );
}

/// A field that stops publishing its text and starts again tells of every run, though it holds the
/// blocks it held: the reader dropped them.
#[test]
fn a_text_that_comes_back_is_told_whole() {
    let mut source = SemanticsIdentitySource::default();
    let blocks = [block(&["one\n"]), block(&["two"])];
    let ids: Vec<Arc<[SemanticsRegionId]>> = vec![
        identities(&mut source, 1).into(),
        identities(&mut source, 1).into(),
    ];
    let text = text_of(&blocks, &ids, TextRunPosition::new(0, 0));
    let (mut fixture, received) = fields(|c| c.set_text_content(text), |_| {});
    fixture
        .rebuild(2, &[], |c| c.set_role(SemanticsRole::Button))
        .flush();
    assert_eq!(told(&received), Vec::<u64>::new());
    fixture
        .rebuild(2, &[], |c| c.set_role(SemanticsRole::TextInput))
        .flush();
    assert_eq!(told(&received), published([&ids[0][0], &ids[1][0]]));
}

/// A position in a text of several blocks counts the runs and the bytes of the whole text, and a
/// scale reaches the runs of each block where it stands.
#[test]
fn a_text_of_blocks_reads_as_one() {
    let mut source = SemanticsIdentitySource::default();
    let blocks = [block(&["one\n", "two\n"]), block(&["six\n", ""])];
    let ids: Vec<Arc<[SemanticsRegionId]>> = vec![
        identities(&mut source, 2).into(),
        identities(&mut source, 2).into(),
    ];
    let text = text_of(&blocks, &ids, TextRunPosition::new(2, 1));
    for (byte, at) in [
        (0, (0, 0)),
        (4, (1, 0)),
        (8, (2, 0)),
        (9, (2, 1)),
        (12, (3, 0)),
    ] {
        let at = TextRunPosition::new(at.0, at.1);
        assert_eq!(text.position_at(byte), Some(at), "byte {byte}");
        assert_eq!(text.position_at_or_before(byte), Some(at), "byte {byte}");
        assert_eq!(text.byte_offset(at), Ok(byte));
    }
    assert_eq!(text.position_at(13), None);
    assert!(text.run(4).is_none() && text.run_identity(4).is_none());

    let scaled = text
        .transformed(&Matrix4::scaling(2.0, 3.0, 1.0))
        .expect("the scale is finite");
    let read = |text: &TextContent| -> Vec<_> {
        text.runs()
            .map(|run| (run.line(), run.byte_range(), run.rect()))
            .collect()
    };
    let line = |at: usize, start: usize, bytes: usize, scale: (f64, f64)| {
        let top = 20.0 * at as f64 * scale.1;
        let width = 10.0 * bytes as f64 * scale.0;
        let rect = Rect::from_ltwh(0.0, top, width, 20.0 * scale.1);
        (at, start..start + bytes, rect)
    };
    let lines = |scale| {
        let lines = [(0, 0, 4), (1, 4, 4), (2, 8, 4), (3, 12, 0)];
        lines.map(|(at, start, bytes)| line(at, start, bytes, scale))
    };
    assert_eq!(read(&text), lines((1.0, 1.0)));
    assert_eq!(read(&scaled), lines((2.0, 3.0)));
    let widths = scaled.run(2).expect("run 2").character_widths();
    assert_eq!(widths, [20.0; 4]);
    assert_eq!(scaled.selection(), text.selection());
}

/// Blocks that are no text are refused: none, one that lies nowhere, and one that holds no text and
/// is not the last, whose byte would be the start of two.
#[test]
fn blocks_that_are_no_text_are_refused() {
    let runs = |blocks: &[(&[&str], Offset)]| {
        let blocks = blocks.iter().map(|&(lines, at)| (block(lines), at));
        TextContent::of_blocks(blocks).map(|text| text.run_count())
    };
    let (top, below) = (Offset::ZERO, Offset::new(0.0, 20.0));
    let nowhere = Offset::new(f64::INFINITY, 0.0);
    assert_eq!(runs(&[(&["one\n"], top), (&[""], below)]), Ok(2));
    assert_eq!(runs(&[]), Err(TextRunError::NoRuns));
    assert_eq!(
        runs(&[(&["one\n"], top), (&["two"], nowhere)]),
        Err(TextRunError::NonFiniteGeometry)
    );
    assert_eq!(
        runs(&[(&["one\n"], top), (&[""], below), (&["two"], below)]),
        Err(TextRunError::EmptyBlock { run: 1 })
    );
}

/// A field that holds its blocks as they were and names their runs anew tells of the runs under
/// their new names, each linked to the ones on its line on both sides.
#[test]
fn runs_named_anew_are_told_though_their_blocks_stand() {
    let mut source = SemanticsIdentitySource::default();
    let line = TextBlock::try_new(vec![
        run("one ", 0, 0, TextDirection::Ltr),
        run("two\n", 4, 0, TextDirection::Ltr),
    ])
    .expect("two runs of one line");
    let blocks = [line, block(&["ten"])];
    let caret = TextRunPosition::new(0, 0);
    let mut named = || -> Vec<Arc<[SemanticsRegionId]>> {
        vec![
            identities(&mut source, 2).into(),
            identities(&mut source, 1).into(),
        ]
    };
    let (before, after) = (named(), named());
    let first = text_of(&blocks, &before, caret);
    let (mut fixture, received) = fields(|c| c.set_text_content(first), |_| {});
    let renamed = text_of(&blocks, &after, caret);
    fixture
        .rebuild(2, &[], |c| c.set_text_content(renamed))
        .flush();
    assert_eq!(
        told(&received),
        published(after.iter().flat_map(|ids| &**ids))
    );
    let received = received.borrow();
    let last = received.last().expect("an update was published");
    let node = |id: SemanticsRegionId| {
        let id = NodeId(id.accessibility_id().as_u64());
        let node = last.nodes.iter().find(|(told, _)| *told == id);
        (id, &node.expect("the run is told").1)
    };
    let (one, two, ten) = (node(after[0][0]), node(after[0][1]), node(after[1][0]));
    assert_eq!(one.1.next_on_line(), Some(two.0));
    assert_eq!(two.1.previous_on_line(), Some(one.0));
    assert_eq!(
        (one.1.previous_on_line(), two.1.next_on_line()),
        (None, None)
    );
    assert_eq!(
        (ten.1.previous_on_line(), ten.1.next_on_line()),
        (None, None)
    );
}

/// A move carries each block, and one that would put any edge of any run past the finite is
/// refused; so is a list of identities a block too short, though the text has as many in all.
#[test]
fn a_text_is_moved_whole_and_named_block_by_block() {
    let content = |rects: [Rect; 2]| {
        let block = |rect| {
            let one = run("one\n", 0, 0, TextDirection::Ltr);
            let wide = TextRunParts::new("", 4, 1, TextDirection::Ltr, rect);
            let last = TextRun::try_new(wide).expect("an empty run");
            TextBlock::try_new(vec![one, last]).expect("contiguous")
        };
        TextContent::of_blocks(rects.map(|rect| (block(rect), Offset::ZERO)))
            .expect("two blocks of two lines")
    };
    let small = Rect::from_ltwh(0.0, 20.0, 1.0, 20.0);
    let text = content([small, small]);
    let moved = text
        .transformed(&Matrix4::translation(3.0, -5.0, 0.0))
        .expect("a finite move");
    for (was, is) in text.runs().zip(moved.runs()) {
        assert_eq!(
            is.rect(),
            was.rect().translate_offset(Offset::new(3.0, -5.0))
        );
    }
    let far = 1.5e308;
    for (rect, by) in [
        (Rect::from_ltrb(-far, 0.0, 0.0, 1.0), (-far, 0.0)),
        (Rect::from_ltrb(0.0, -far, 1.0, 0.0), (0.0, -far)),
        (Rect::from_ltrb(0.0, 0.0, far, 1.0), (far, 0.0)),
        (Rect::from_ltrb(0.0, 0.0, 1.0, far), (0.0, far)),
    ] {
        let text = content([small, rect]);
        let moved = text.transformed(&Matrix4::translation(by.0, by.1, 0.0));
        assert_eq!(moved, None, "{rect:?} by {by:?}");
    }

    let mut source = SemanticsIdentitySource::default();
    let lists = [3, 1].map(|count| identities(&mut source, count).into());
    assert_eq!(
        text.with_run_identities(lists.into()),
        Err(TextRunError::IdentityCountMismatch {
            runs: 4,
            identities: 4
        })
    );
}
