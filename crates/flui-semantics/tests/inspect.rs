//! What a semantics node says of itself to the inspection model: a value assistive technology
//! would be told differently is told differently there, and nothing in it depends on the process.

use std::num::NonZeroUsize;

use flui_foundation::geometry::{AxisDirection, Rect};
use flui_foundation::inspect::{Level, Plain, SnapshotQuery, render, snapshot};
use flui_foundation::{FocusNodeId, IdMint, NativeViewId, TextDirection};
use flui_semantics::{
    CellPosition, DocumentPosition, DocumentSelection, NumericRange, SemanticsAnchor,
    SemanticsCollection, SemanticsCollectionKind, SemanticsConfiguration, SemanticsRelation,
    SetSize, SortDirection, TableShape, TextContent, TextRun, TextRunParts, TextRunPosition,
    TextRunSelection,
};

use crate::fixture::{Fixture, render_id};

/// What a mount shares between its nodes, minted afresh by each one.
struct Minted {
    title: SemanticsAnchor,
    body: SemanticsAnchor,
    focus: FocusNodeId,
    other_focus: FocusNodeId,
    view: NativeViewId,
}

impl Minted {
    /// The ids of a process that minted `before` of each already.
    fn after(before: u64) -> Self {
        let focus = IdMint::<FocusNodeId>::starting_after(before);
        let views = IdMint::<NativeViewId>::starting_after(before);
        Self {
            title: SemanticsAnchor::new(),
            body: SemanticsAnchor::new(),
            focus: focus.next().expect("an id is left"),
            other_focus: focus.next().expect("an id is left"),
            view: views.next().expect("an id is left"),
        }
    }
}

type Configure = fn(&mut SemanticsConfiguration, &Minted);

/// The description of a window whose first node is the title, whose second is the body and holds
/// the focus, and whose third is configured by `configure`.
fn description(minted: &Minted, configure: Configure) -> String {
    let mut fixture = Fixture::new();
    fixture
        .add(None, 1, (0.0, 0.0, 100.0, 100.0), |_| {})
        .add(Some(1), 2, (0.0, 0.0, 100.0, 20.0), |config| {
            config.add_anchor(minted.title.clone());
        })
        .add(Some(1), 3, (0.0, 20.0, 100.0, 20.0), |config| {
            config.add_anchor(minted.body.clone());
            config.set_focus_node(minted.focus);
        })
        .add(Some(1), 4, (0.0, 40.0, 100.0, 60.0), |config| {
            configure(config, minted);
        });
    let tree =
        snapshot(fixture.owner.tree(), SnapshotQuery::default()).expect("the tree has a root");
    let mut text = String::new();
    render(&tree, Level::Summary, &Plain, &mut text).expect("a string takes every write");
    text
}

fn at(index: usize) -> NonZeroUsize {
    NonZeroUsize::new(index).expect("a place counts from one")
}

/// The word `ab`, its second character at `second` and `width` wide, the run at `top`.
fn word(second: f32, width: f32, top: f64) -> TextRunParts {
    let mut parts = TextRunParts::new(
        "ab",
        0,
        0,
        TextDirection::Ltr,
        Rect::from_ltwh(0.0, top, 20.0, 10.0),
    );
    parts.character_lengths = vec![1, 1];
    parts.character_positions = vec![0.0, second];
    parts.character_widths = vec![10.0, width];
    parts.word_starts = vec![0];
    parts
}

fn content(parts: TextRunParts) -> TextContent {
    let run = TextRun::try_new(parts).expect("the run is whole");
    TextContent::try_new(vec![run]).expect("one run is a text")
}

fn select(config: &mut SemanticsConfiguration, text: &SemanticsAnchor, byte: usize) {
    config.set_document_selection(Some(DocumentSelection::new(
        DocumentPosition::new(text.clone(), 0),
        DocumentPosition::new(text.clone(), byte),
    )));
}

/// Two configurations a row, which differ in what it names alone.
const ROWS: &[(&str, Configure, Configure)] = &[
    (
        "the node a relation leads to",
        |c, m| c.add_relation(SemanticsRelation::LabelledBy, m.title.clone()),
        |c, m| c.add_relation(SemanticsRelation::LabelledBy, m.body.clone()),
    ),
    (
        "what a relation says",
        |c, m| c.add_relation(SemanticsRelation::DescribedBy, m.title.clone()),
        |c, m| c.add_relation(SemanticsRelation::Details, m.title.clone()),
    ),
    (
        "the kind of a collection",
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::List,
                None,
            ));
        },
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::Tree,
                None,
            ));
        },
    ),
    (
        "the length of a collection",
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::List,
                Some(3),
            ));
        },
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::List,
                Some(4),
            ));
        },
    ),
    (
        "who numbers a collection",
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::List,
                None,
            ));
        },
        |c, _| {
            c.set_lazy_collection(SemanticsCollection::new(
                SemanticsCollectionKind::List,
                None,
            ));
        },
    ),
    (
        "who gave an index",
        |c, _| c.set_position_in_set(2),
        |c, _| c.set_collection_index(render_id(9, 5), 2),
    ),
    (
        "the size of a set",
        |c, _| c.set_size_of_set(SetSize::Known(3)),
        |c, _| c.set_size_of_set(SetSize::Unknown),
    ),
    (
        "the rows of a table",
        |c, _| c.set_table_shape(TableShape::new(SetSize::Known(3), SetSize::Known(2))),
        |c, _| c.set_table_shape(TableShape::new(SetSize::Known(4), SetSize::Known(2))),
    ),
    (
        "the columns of a table",
        |c, _| c.set_table_shape(TableShape::new(SetSize::Known(3), SetSize::Known(2))),
        |c, _| c.set_table_shape(TableShape::new(SetSize::Known(3), SetSize::Unknown)),
    ),
    (
        "the row and the column of a cell",
        |c, _| c.set_cell_position(CellPosition::new(at(1), at(2))),
        |c, _| c.set_cell_position(CellPosition::new(at(2), at(1))),
    ),
    (
        "the span of a cell",
        |c, _| c.set_cell_position(CellPosition::new(at(1), at(1)).spanning(at(2), at(1))),
        |c, _| c.set_cell_position(CellPosition::new(at(1), at(1)).spanning(at(1), at(2))),
    ),
    (
        "the order of a column",
        |c, _| c.set_sort_direction(SortDirection::Ascending),
        |c, _| c.set_sort_direction(SortDirection::Descending),
    ),
    (
        "the value of a range",
        |c, _| c.set_numeric_range(range(2.0, 1.0)),
        |c, _| c.set_numeric_range(range(3.0, 1.0)),
    ),
    (
        "the step of a range",
        |c, _| c.set_numeric_range(range(2.0, 1.0)),
        |c, _| c.set_numeric_range(range(2.0, 0.5)),
    ),
    (
        "the jump of a range",
        |c, _| c.set_numeric_range(range(2.0, 1.0)),
        |c, _| c.set_numeric_range(range(2.0, 1.0).with_jump(5.0).expect("5 is a jump")),
    ),
    (
        "the direction a page scrolls in",
        |c, _| c.set_scroll_axis_direction(AxisDirection::TopToBottom),
        |c, _| c.set_scroll_axis_direction(AxisDirection::BottomToTop),
    ),
    (
        "where a character stands",
        |c, _| c.set_text_content(content(word(10.0, 10.0, 0.0))),
        |c, _| c.set_text_content(content(word(11.0, 10.0, 0.0))),
    ),
    (
        "how wide a character is",
        |c, _| c.set_text_content(content(word(10.0, 10.0, 0.0))),
        |c, _| c.set_text_content(content(word(10.0, 9.0, 0.0))),
    ),
    (
        "where a run stands",
        |c, _| c.set_text_content(content(word(10.0, 10.0, 0.0))),
        |c, _| c.set_text_content(content(word(10.0, 10.0, 5.0))),
    ),
    (
        "the caret of a text",
        |c, _| c.set_text_content(content_with_caret(0)),
        |c, _| c.set_text_content(content_with_caret(1)),
    ),
    (
        "the end of a document's selection",
        |c, m| select(c, &m.title, 1),
        |c, m| select(c, &m.title, 2),
    ),
    (
        "the text a document's selection is in",
        |c, m| select(c, &m.title, 1),
        |c, m| select(c, &m.body, 1),
    ),
    (
        "the runs a link takes from its paragraph",
        |c, _| c.set_hosted_runs(Some(0..2)),
        |c, _| c.set_hosted_runs(Some(1..2)),
    ),
    (
        "the focus node it stands for",
        |c, m| c.set_focus_node(m.focus),
        |c, m| c.set_focus_node(m.other_focus),
    ),
    (
        "that a view of the system stands there",
        |_, _| {},
        |c, m| c.set_native_view(m.view),
    ),
];

fn range(value: f64, step: f64) -> NumericRange {
    NumericRange::try_new(value, 0.0, 10.0, step).expect("the value is in the range")
}

fn content_with_caret(character: usize) -> TextContent {
    content(word(10.0, 10.0, 0.0))
        .with_selection(TextRunSelection::collapsed(TextRunPosition::new(
            0, character,
        )))
        .expect("the caret is in the text")
}

/// Fails if a node's description leaves out something its configuration publishes, so that a
/// stale value of it moves no `Semantics` record (ADR-0406 §2).
#[test]
fn a_change_of_one_published_value_changes_the_description() {
    let minted = Minted::after(0);
    let unmoved: Vec<&str> = ROWS
        .iter()
        .filter(|(_, one, other)| description(&minted, *one) == description(&minted, *other))
        .map(|(name, ..)| *name)
        .collect();
    assert!(unmoved.is_empty(), "not described: {unmoved:?}");
}

/// Fails if a description holds an address or an id a process mints (ADR-0406 §2).
#[test]
fn two_mounts_of_one_tree_describe_themselves_alike() {
    let (first, second) = (Minted::after(0), Minted::after(500));
    for (name, one, other) in ROWS {
        for configure in [one, other] {
            assert_eq!(
                description(&first, *configure),
                description(&second, *configure),
                "{name}"
            );
        }
    }
}

/// Configurations and what the last node says of each between its rects and its actions.
const LINES: &[(Configure, &str)] = &[
    (
        |c, m| {
            c.add_relation(SemanticsRelation::DescribedBy, m.title.clone());
            c.add_relation(SemanticsRelation::Details, m.body.clone());
            c.add_relation(SemanticsRelation::DescribedBy, m.body.clone());
            c.set_document_selection(Some(DocumentSelection::new(
                DocumentPosition::new(m.title.clone(), 1),
                DocumentPosition::new(m.body.clone(), 2),
            )));
            c.set_hosted_runs(Some(3..5));
            c.set_native_view(m.view);
            c.set_focus_node(m.focus);
        },
        "native_view=NativeView#1  \
         document_selection_anchor=SemanticsAnchor#1  document_selection_anchor_byte=1  \
         document_selection_focus=SemanticsAnchor#2  document_selection_focus_byte=2  \
         hosted_runs_start=3  hosted_runs_end=5  \
         described_by=[SemanticsAnchor#1, SemanticsAnchor#2]  details=[SemanticsAnchor#2]  \
         focus_node=FocusNode#1",
    ),
    (
        |c, _| {
            c.set_collection(SemanticsCollection::new(
                SemanticsCollectionKind::Tree,
                Some(7),
            ));
            c.set_table_shape(TableShape::new(SetSize::Known(3), SetSize::Unknown));
            c.set_cell_position(CellPosition::new(at(2), at(4)).spanning(at(5), at(6)));
            c.set_numeric_range(
                NumericRange::try_new(2.0, 1.0, 9.0, 0.5)
                    .and_then(|range| range.with_jump(4.0))
                    .expect("the value is in the range"),
            );
        },
        "role=tree  size_of_set=7  table_rows=3  table_columns=Unknown  \
         cell_row=2  cell_column=4  cell_row_span=5  cell_column_span=6  \
         range_value=2  range_min=1  range_max=9  range_step=0.5  range_jump=4  \
         collection=Tree  collection_count=7  collection_origin=Authored",
    ),
    (
        |c, _| {
            let mut second = TextRunParts::new(
                "גד",
                2,
                1,
                TextDirection::Rtl,
                Rect::from_ltwh(0.0, 10.0, 20.0, 10.0),
            );
            second.character_lengths = vec![2, 2];
            second.character_positions = vec![0.0, 12.0];
            second.character_widths = vec![12.0, 8.0];
            second.word_starts = vec![1];
            let runs = [word(10.0, 9.0, 0.0), second]
                .map(|parts| TextRun::try_new(parts).expect("the run is whole"));
            c.set_text_content(
                TextContent::try_new(runs.into())
                    .and_then(|text| {
                        text.with_selection(TextRunSelection::new(
                            TextRunPosition::new(0, 1),
                            TextRunPosition::new(1, 2),
                        ))
                    })
                    .expect("the runs follow each other and hold the selection"),
            );
        },
        "text_runs=[\"ab\", \"גד\"]  text_run_starts=[0, 2]  text_run_lines=[0, 1]  \
         text_run_directions=[Ltr, Rtl]  text_run_rects=[0,0 20x10, 0,10 20x10]  \
         text_character_lengths=[1, 1, 2, 2]  text_character_positions=[0, 10, 0, 12]  \
         text_character_widths=[10, 9, 12, 8]  text_word_starts=[0, 3]  \
         text_selection_anchor_run=0  text_selection_anchor_character=1  \
         text_selection_focus_run=1  text_selection_focus_character=2",
    ),
];

/// Fails if a published value is written under another's name, twice, or not at all: a value that
/// moves with another of its kind is missed by a comparison of two descriptions.
#[test]
fn each_published_value_is_written_under_its_name() {
    let minted = Minted::after(0);
    for (configure, said) in LINES {
        let text = description(&minted, *configure);
        let line = text.lines().last().expect("a line a node");
        let line = line
            .strip_prefix("  SemanticsNode s4  rect=0,40 100x60  reveal_rect=0,40 100x60  ")
            .and_then(|line| line.strip_suffix("  actions=[]  custom_actions=[]"));
        assert_eq!(line, Some(*said));
    }
}
